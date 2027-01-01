// @vitest-environment jsdom
import { formatText, type DisplayText } from "../i18n/messages";
import { act, cleanup, fireEvent, render, renderHook, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useRef, useState, type ReactNode } from "react";
import type { Terminal as HeadlessTerminal } from "@xterm/headless";
import type {
  AttachmentEvent,
  ReplaceEvent,
  HiddenActivityEvent,
  HistoryReadyEvent,
  OpenAttachmentRequest,
  SessionSummary,
  SessionView,
} from "../../lib/types";
import { sessionKey } from "../targets/targets";
import { decodeBase64, encodeBase64 } from "../../lib/bytes";
import type { PaneUpdate } from "../terminal/TabActivityContext";
import { XtermRenderer } from "../terminal/XtermRenderer";
import { useAttachment, type AttachmentActions } from "./useAttachment";
import { useSessionAttachments } from "./useSessionAttachments";
import { reconnectComponentAttachments, resetComponentAttachments, resizeSessionDivider, resizeSessionPane, setSessionViewZoom, toggleSessionResizeWithWindow } from "./componentActions";
import { NotificationProvider } from "../notifications/NotificationContext";
import { NotificationStore } from "../notifications/NotificationStore";
import { useWorkbenchNotifications } from "../notifications/useWorkbenchNotifications";
import { useAttachmentNotifications } from "../notifications/useAttachmentNotifications";
import { ManualReconnectProvider, type ManualReconnectRequest } from "./ManualReconnect";
import { ViewDividers } from "../../components/terminal/ViewDividers";
import { TerminalStatisticsProvider } from "../statistics/TerminalStatisticsContext";
import { TerminalStatisticsStore } from "../statistics/TerminalStatisticsStore";

const xterm = vi.hoisted(() => ({
  instances: [] as {
    terminal: HeadlessTerminal;
    container: HTMLElement;
    dispose: ReturnType<typeof vi.fn>;
  }[],
}));

vi.mock("../terminal/extensions/workerFactory", () => import("../terminal/extensions/testWorker"));

// Exercise the real presenter/parser and hook together without browser canvas.
vi.mock("@xterm/xterm", async () => {
  const { Terminal } = await import("@xterm/headless");
  return {
    Terminal: class {
      static strings = { promptLabel: "Terminal input", tooMuchOutput: "" };

      constructor(options: ConstructorParameters<typeof Terminal>[0]) {
        const terminal = new Terminal({ ...options, allowProposedApi: true });
        const dispose = vi.fn(() => terminal.dispose());
        let input: HTMLTextAreaElement | null = null;
        return {
          get _core() { return (terminal as unknown as { _core: unknown })._core; },
          get options() { return terminal.options; },
          get buffer() { return terminal.buffer; },
          get modes() { return terminal.modes; },
          get parser() { return terminal.parser; },
          onTitleChange: terminal.onTitleChange,
          get cols() { return terminal.cols; },
          get rows() { return terminal.rows; },
          write: (data: Uint8Array, callback: () => void) => terminal.write(data, callback),
          resize: (columns: number, rows: number) => terminal.resize(columns, rows),
          reset: () => terminal.reset(),
          refresh: () => undefined,
          onScroll: terminal.onScroll,
          getSelectionPosition: () => undefined,
          scrollLines: (lines: number) => terminal.scrollLines(lines),
          scrollToLine: (line: number) => terminal.scrollToLine(line),
          scrollToBottom: () => terminal.scrollToBottom(),
          registerMarker: (offset: number) => terminal.registerMarker(offset),
          dispose,
          open: (container: HTMLElement) => {
            input = document.createElement("textarea");
            container.append(input);
            xterm.instances.push({ terminal, container, dispose });
          },
          loadAddon: () => undefined,
          onData: () => undefined,
          onBinary: () => undefined,
          focus: () => input?.focus(),
        };
      }
    },
  };
});
vi.mock("@xterm/addon-fit", () => ({
  FitAddon: class {
    proposeDimensions() { return { cols: 80, rows: 24 }; }
  },
}));
// Headless xterm has no DOM linkifier; gesture coverage uses the real browser
// terminal in XtermRenderer.test.ts and terminalLinks.test.ts.
vi.mock("../terminal/terminalLinks", () => ({
  installTerminalLinks: () => ({ dispose() {} }),
}));

const api = vi.hoisted(() => ({
  openAttachment: vi.fn(),
  acknowledgeAttachmentEvent: vi.fn(),
  detachAttachment: vi.fn(),
  requestAttachmentCheckpoint: vi.fn(),
  attachmentHistoryFind: vi.fn(),
  setAttachmentDeliveryMode: vi.fn(),
  acquireAttachmentLease: vi.fn(),
  respondAttachmentInput: vi.fn(),
  releaseAttachmentLease: vi.fn(),
  resizeAttachment: vi.fn(),
  resizeAttachmentPane: vi.fn(),
  resizeAttachmentDivider: vi.fn(),
  setAttachmentViewZoom: vi.fn(),
  sendInput: vi.fn(),
  sessionCache: vi.fn(),
  sshConnectionStatus: vi.fn(),
}));
vi.mock("../../lib/tauri", () => api);

const size = { columns: 80, rows: 24, pixel_width: null, pixel_height: null };
const first: SessionSummary = {
  target: { kind: "local" },
  session_id: "first",
  terminal_id: "first-terminal",
  view_id: "first-view",
  name: "first",
  status: "running",
  next_sequence: "0",
  terminal_size: size,
};
const second: SessionSummary = { ...first, session_id: "second", terminal_id: "second-terminal", view_id: "second-view", name: "second" };
const sessions = [first, second];
let renderer: XtermRenderer;
const pane_renderers: XtermRenderer[] = [];
let container: HTMLElement;
let channels: Map<string, (event: AttachmentEvent) => void>;

function checkpoint(attachment_id: string, text: string, sequence = "0"): ReplaceEvent {
  return {
    event_type: "replace",
    attachment_id,
    event_id: `checkpoint-${attachment_id}-${sequence}`,
    checkpoint: {
      format: "vt",
      format_version: 1,
      terminal_size: size,
      sequence,
      payload_base64: btoa(text),
      input_prefix_base64: "",
    },
    history: {
      format: "lines",
      format_version: 1,
      sequence,
      generation: "0",
      revision: "0",
      retained_bytes: "0",
      truncated: false,
      lines: [],
    },
    history_gap: false,
  };
}

function syncedHistory(initial: ReplaceEvent): HistoryReadyEvent {
  return {
    event_type: "history_ready", attachment_id: initial.attachment_id,
    snapshot_id: initial.history_manifest?.snapshot_id ?? "snapshot",
    rows: [{ text: "older history", wrapped: false }],
  };
}

function withHistoryManifest(initial: ReplaceEvent): ReplaceEvent {
  return { ...initial, history_manifest: {
    snapshot_id: "snapshot", sequence: initial.checkpoint.sequence, generation: "0", revision: "0",
    total_rows: "1", deferred_rows: "0", total_bytes: "1", total_lines: "1", first_line: "0", truncated: false,
    content_hash: "synthetic", scrollback_limit: "10000",
  } };
}

function visibleTerminal() {
  return [...xterm.instances].reverse().find((instance) => {
    const session = instance.container.closest<HTMLElement>(".terminal-session");
    return instance.container.isConnected && session && !session.hidden;
  })!;
}

function line(terminal: HeadlessTerminal, row = 0) {
  return terminal.buffer.active.getLine(row)?.translateToString(true);
}

async function emit(event: AttachmentEvent) {
  await act(async () => { channels.get(event.attachment_id)!(event); });
  if ("event_id" in event) {
    // The ACK call precedes applied-state publication; flush its continuation.
    await act(async () => {
      await waitFor(() => expect(api.acknowledgeAttachmentEvent).toHaveBeenCalledWith({
        attachment_id: event.attachment_id,
        event_id: event.event_id,
      }));
    });
  }
}

function output(attachment_id: string, sequence_start: number, text: string): AttachmentEvent {
  const sequence_end = sequence_start + text.length;
  return {
    event_type: "advance", kind: "raw",
    attachment_id,
    event_id: `output-${attachment_id}-${sequence_start}-${sequence_end}`,
    sequence_start: String(sequence_start),
    sequence_end: String(sequence_end),
    data_base64: btoa(text),
  };
}

beforeEach(() => {
  vi.resetAllMocks();
  vi.stubGlobal("ResizeObserver", class { observe() {} disconnect() {} });
  xterm.instances.length = 0;
  channels = new Map();
  container = document.createElement("div");
  document.body.append(container);
  renderer = new XtermRenderer(container, () => undefined, size);
  api.sessionCache.mockResolvedValue({ kind: "loaded", cache: null });
  api.detachAttachment.mockResolvedValue(undefined);
  api.requestAttachmentCheckpoint.mockResolvedValue(undefined);
  api.setAttachmentDeliveryMode.mockResolvedValue(undefined);
  api.acknowledgeAttachmentEvent.mockResolvedValue(undefined);
  api.openAttachment.mockImplementation(async (
    request: OpenAttachmentRequest,
    on_event: (event: AttachmentEvent) => void,
  ) => {
    const attachment_id = `attachment-${channels.size}`;
    channels.set(attachment_id, on_event);
    return {
      attached: {
        attachment_id,
        session: sessions.find((session) => session.session_id === request.session || session.terminal_id === request.session),
        replay_from: request.resume_from ?? "0",
        history_gap: false,
        terminal_size_mismatch: false,
        input_lease: { held: true, owned_by_client: true },
        layout_lease: { held: false, owned_by_client: false },
        shell_state: {
          shell_type: "unknown",
          cwd: null,
          running_command: null,
          prompt_phase: "unknown",
          tui_hint: "unknown",
          revision: "0",
          observed_sequence: "0",
        },
      },
      close: vi.fn(),
    };
  });
});

afterEach(async () => {
  cleanup();
  vi.unstubAllGlobals();
  vi.useRealTimers();
  for (const pane_renderer of pane_renderers.splice(0)) pane_renderer.dispose();
  renderer.dispose();
  container.remove();
  await Promise.resolve();
});

describe("terminal input delivery", () => {
  const encoder = new TextEncoder();
  async function mountInput() {
    const { result } = renderHook(() => useAttachment(renderer));
    await act(async () => { await result.current.connect(first); });
    const attachment_id = result.current.state.attachment_id!;
    const input = (text: string) => result.current.handleInput(encoder.encode(text));
    const lease = (owned: boolean, notification = false) => emit({
      event_type: "lease_status", attachment_id, lease: "input", notification,
      status: { held: true, owned_by_client: owned },
    });
    const sent = () => api.sendInput.mock.calls.map(([request]) => new TextDecoder().decode(decodeBase64(request.data_base64)));
    return { result, attachment_id, input, lease, sent };
  }

  it("keeps a bracketed UTF-8 paste intact, reports busy or oversized input, and preserves later typing", async () => {
    const { result, input, lease, sent } = await mountInput();
    let finish!: () => void;
    api.sendInput.mockReturnValueOnce(new Promise<void>((resolve) => { finish = resolve; }));
    const paste = "\x1b[200~" + "界".repeat(24_000) + "\x1b[201~";
    act(() => {
      input(paste);
      input(paste);
      input("x");
    });
    expect(result.current.state).toMatchObject({ phase: "attached", message: { id: "attachment.input_queue_full" } });
    await lease(true, true);
    // The UTF-8 bytes of the text alone fit, the two delimiters put it over.
    act(() => input("\x1b[200~" + "é".repeat(512 * 1024) + "\x1b[201~"));
    expect(result.current.state).toMatchObject({ phase: "attached", message: { id: "attachment.input_too_large" } });
    expect(api.sendInput).toHaveBeenCalledOnce();
    await act(async () => finish());
    expect(sent()).toEqual([paste, "x"]);
    expect(api.detachAttachment).not.toHaveBeenCalled();
  });

  it.each(["completed", "rejected"])("retires unsent input across lease loss even with a late %s send", async (outcome) => {
    const { result, input, lease, sent } = await mountInput();
    let finish!: () => void;
    api.sendInput.mockReturnValueOnce(new Promise<void>((resolve, reject) => {
      finish = outcome === "completed" ? resolve : () => reject(new Error("old input failed"));
    }));
    input("before");
    input("p".repeat(70_000));
    await lease(false, true);
    input("while read only");
    await lease(true, true);
    input("after");
    expect(sent()).toEqual(["before", "after"]);
    await act(async () => finish());
    await act(async () => input("next"));
    expect(sent()).toEqual(["before", "after", "next"]);
    expect(result.current.state.phase).toBe("attached");
    expect(api.detachAttachment).not.toHaveBeenCalled();
  });

  it("discards a queued paste when a loan and its return arrive as one update", async () => {
    const { result, attachment_id, input, sent } = await mountInput();
    let finish!: () => void;
    api.sendInput.mockReturnValueOnce(new Promise<void>((resolve) => { finish = resolve; }));
    input("before");
    input("old paste");
    await emit({ event_type: "lease_status", attachment_id, lease: "input", notification: true,
      status: { held: true, owned_by_client: true, input_control: { revision: 4 } } });
    input("after");
    await act(async () => finish());
    expect(sent()).toEqual(["before", "after"]);
    expect(api.sendInput.mock.lastCall![0].input_revision).toBe(4);
    expect(result.current.state.phase).toBe("attached");
  });

  it("keeps the connection live when native input loses ownership before the window sees it", async () => {
    const { result, input, lease, sent } = await mountInput();
    api.sendInput.mockRejectedValueOnce({ code: "input_lease_required", message: "Stale input" });
    await act(async () => { input("before"); input("queued"); });
    await lease(false, true);
    input("read-only");
    expect(sent()).toEqual(["before"]);
    expect(result.current.state.phase).toBe("attached");
    expect(api.detachAttachment).not.toHaveBeenCalled();
  });

  it("stops admitting input at release and ignores an obsolete rejection after reacquiring", async () => {
    const { result, input, lease, sent } = await mountInput();
    let finish!: () => void;
    api.sendInput.mockReturnValueOnce(new Promise<void>((resolve) => { finish = resolve; }));
    input("before");
    input("queued");
    let rejectRelease!: (error: unknown) => void;
    api.releaseAttachmentLease.mockReturnValueOnce(new Promise<void>((_, reject) => { rejectRelease = reject; }));
    let release!: Promise<void>;
    act(() => { release = result.current.toggleInputLease(); });
    input("during release");
    await lease(true, true);
    await act(async () => finish());
    input("still releasing");
    expect(result.current.state.input_lease.owned_by_client).toBe(false);
    await lease(false);
    await act(async () => result.current.toggleInputLease());
    await lease(true);
    await act(async () => {
      rejectRelease(new Error("old release failed"));
      await release;
    });
    await act(async () => input("after"));
    expect(sent()).toEqual(["before", "after"]);
    expect(result.current.state.phase).toBe("attached");
    expect(api.detachAttachment).not.toHaveBeenCalled();
  });

  it("keeps a release pending when an earlier keystroke fails and handles the release rejection", async () => {
    const { result, attachment_id, input } = await mountInput();
    await act(async () => input("x"));
    let rejectRelease!: (error: unknown) => void;
    api.releaseAttachmentLease.mockReturnValueOnce(new Promise<void>((_, reject) => { rejectRelease = reject; }));
    let release!: Promise<void>;
    act(() => { release = result.current.toggleInputLease(); });
    await emit({ event_type: "server_error", attachment_id, code: "input_lease_required", message: "Input unavailable" });
    expect(result.current.state.input_lease_request).toEqual({ status: "pending", acquire: false });
    await act(async () => result.current.toggleInputLease());
    expect(api.acquireAttachmentLease).not.toHaveBeenCalled();
    await act(async () => {
      rejectRelease({ code: "protocol_version_mismatch", message: "Update required" });
      await release;
    });
    expect(result.current.state).toMatchObject({ phase: "error", error_code: "protocol_version_mismatch", attachment_id: null });
    expect(api.detachAttachment).toHaveBeenCalledWith({ attachment_id });
  });

  it("discards queued input after a process exits without blocking the replacement attachment", async () => {
    const { result, attachment_id, input, sent } = await mountInput();
    let finish!: () => void;
    api.sendInput.mockReturnValueOnce(new Promise<void>((resolve) => { finish = resolve; }));
    input("before");
    input("old paste");
    await emit({ event_type: "session_ended", attachment_id, session_id: first.session_id, exit_code: 0 });
    input("after exit");
    await act(async () => result.current.connect(second));
    input("new");
    expect(sent()).toEqual(["before", "new"]);
    expect(api.sendInput.mock.lastCall![0].attachment_id).toBe(result.current.state.attachment_id);
    await act(async () => finish());
    expect(sent()).toEqual(["before", "new"]);
  });
});

describe("on-demand scrollback", () => {
  function page(id: string, depth: number) {
    const event = withHistoryManifest(checkpoint(id, "live"));
    const lines = Array.from({ length: depth }, (_, index) => "row " + (10_000 - depth + index));
    event.history.lines = lines.slice(-64);
    Object.assign(event.history_manifest!, {
      snapshot_id: String(depth), total_rows: String(depth), deferred_rows: String(10_000 - depth),
      total_lines: String(depth), first_line: String(depth - 64),
    });
    return { event, ready: { ...syncedHistory(event), rows: lines.map((text) => ({ text, wrapped: false })) } };
  }

  it("fetches only near the top, preserves the reviewed row and catches up to live output", async () => {
    const { result } = renderHook(() => useAttachment(renderer));
    await act(async () => { await result.current.connect(first); });
    const id = result.current.state.attachment_id!;
    const firstPage = page(id, 64);
    await emit(firstPage.event);
    await emit(firstPage.ready);
    await waitFor(() => expect(result.current.state.history_loading).toBe(false));
    expect(result.current.state).toMatchObject({ history_gap: false, history_limited: false });
    const initial = visibleTerminal().terminal;
    initial.scrollLines(-10);
    expect(api.requestAttachmentCheckpoint).not.toHaveBeenCalled();
    initial.scrollToLine(23);
    initial.scrollToLine(21);
    expect(api.requestAttachmentCheckpoint).toHaveBeenCalledExactlyOnceWith({ attachment_id: id, history_rows: 256 });
    const secondPage = page(id, 256);
    await emit(secondPage.event);
    await emit(firstPage.ready);
    expect(visibleTerminal().terminal).toBe(initial);
    expect(result.current.state.history_loading).toBe(true);
    await emit(output(id, 0, "\r\n".repeat(size.rows) + "current"));
    await emit(secondPage.ready);
    await waitFor(() => expect(result.current.state.history_loading).toBe(false));
    const expanded = visibleTerminal().terminal;
    const buffer = expanded.buffer.normal;
    expect(line(expanded, buffer.viewportY)).toBe("row 9957");
    expect(line(expanded, buffer.baseY + size.rows - 1)).toBe("current");
    expect(buffer.baseY).toBe(257);
    expect(api.requestAttachmentCheckpoint).toHaveBeenCalledOnce();
    expect(renderer.historyDepth()).toBe(256);
  });

  it("passes the verified suffix to xterm and searches the saved prefix on the same attachment", async () => {
    const open = api.openAttachment.getMockImplementation()!;
    api.openAttachment.mockImplementationOnce(async (...args) => {
      const response = await open(...args);
      return { ...response, attached: { ...response.attached, history_windows: true } };
    });
    api.attachmentHistoryFind.mockResolvedValue({ ranges: [] });
    const { result } = renderHook(() => useAttachment(renderer));
    await act(async () => { await result.current.connect(first); });
    const attachment_id = result.current.state.attachment_id!;
    const initial = page(attachment_id, 64);
    await emit(initial.event);
    await emit(initial.ready);
    await waitFor(() => expect(result.current.state.history_loading).toBe(false));
    renderer.find({ term: "Absent" });
    const { find_id } = api.requestAttachmentCheckpoint.mock.calls[0][0];
    expect(api.requestAttachmentCheckpoint).toHaveBeenCalledExactlyOnceWith({ attachment_id, history_rows: 10_000, find_id: expect.any(Number) });
    const { event, ready } = page(attachment_id, 600);
    event.history_manifest!.deferred_rows = "0";
    await emit(event);
    await emit({ ...ready, rows: ready.rows.slice(-256), find_prefix: { id: find_id, rows: 344 } });
    await waitFor(() => expect(api.attachmentHistoryFind).toHaveBeenCalledWith({
      attachment_id, find_id, action: { kind: "search", snapshot_id: "600", term: "absent", case_sensitive: false, whole_word: false },
    }));
    expect(result.current.state).toMatchObject({ history_loading: false, history_gap: false });
    expect(visibleTerminal().terminal.buffer.normal.baseY).toBe(256);
    renderer.clearFind();
    expect(api.attachmentHistoryFind).toHaveBeenLastCalledWith({ attachment_id, find_id, action: { kind: "release" } });
  });

  it("recovers a short buffer via a full checkpoint on a cursor-only reconnect to an older daemon", async () => {
    const open = api.openAttachment.getMockImplementation()!;
    for (const history_windows of [true, false]) {
      api.openAttachment.mockImplementationOnce(async (...args) => {
        const response = await open(...args);
        return { ...response, attached: { ...response.attached, history_windows } };
      });
    }
    const { result } = renderHook(() => useAttachment(renderer));
    await act(async () => { await result.current.connect(first); });
    const firstPage = page(result.current.state.attachment_id!, 64);
    await emit(firstPage.event);
    await emit(firstPage.ready);
    await waitFor(() => expect(result.current.state.history_loading).toBe(false));
    expect(visibleTerminal().terminal.options.scrollback).toBe(256);
    await emit({ event_type: "attachment_exited", attachment_id: firstPage.event.attachment_id,
      reason: "connection_closed", next_sequence: "0", received_sequence: "0", exit_code: null });
    await act(async () => { await result.current.reconnect(); });
    expect(api.openAttachment.mock.lastCall?.[0].resume_from).toBe("0");
    const id = result.current.state.attachment_id!;
    visibleTerminal().terminal.scrollToLine(0);
    expect(api.requestAttachmentCheckpoint).toHaveBeenCalledExactlyOnceWith({ attachment_id: id });
    const full = page(id, 600);
    full.event.history_manifest!.deferred_rows = "0";
    await emit(full.event);
    await emit(full.ready);
    await waitFor(() => expect(result.current.state.history_loading).toBe(false));
    expect(visibleTerminal().terminal.options.scrollback).toBe(10000);
    expect(visibleTerminal().terminal.buffer.normal.baseY).toBe(600);
  });

  it("reopens at the requested depth if the connection closes before its checkpoint", async () => {
    const { result } = renderHook(() => useAttachment(renderer));
    await act(async () => { await result.current.connect(first); });
    const id = result.current.state.attachment_id!;
    const firstPage = page(id, 64);
    await emit(firstPage.event);
    await emit(firstPage.ready);
    await waitFor(() => expect(result.current.state.history_loading).toBe(false));

    let fail!: (reason: Error) => void;
    api.requestAttachmentCheckpoint.mockImplementationOnce(() => new Promise<void>((_, reject) => { fail = reject; }));
    visibleTerminal().terminal.scrollToLine(0);
    expect(api.requestAttachmentCheckpoint).toHaveBeenCalledExactlyOnceWith({ attachment_id: id, history_rows: 256 });
    await act(async () => { await result.current.reconnect(); });
    expect(api.openAttachment.mock.lastCall?.[0]).toMatchObject({ history_rows: 256, resume_from: null });
    const next = result.current.state.attachment_id!;
    expect(next).not.toBe(id);
    await act(async () => fail(new Error("old connection closed")));
    expect(renderer.historyDepth()).toBe(256);

    const expanded = page(next, 256);
    await emit(expanded.event);
    await emit(expanded.ready);
    await waitFor(() => expect(result.current.state.history_loading).toBe(false));
    expect(visibleTerminal().terminal.buffer.normal.baseY).toBe(256);
    expect(renderer.resumeSequence()).toBe("0");
    visibleTerminal().terminal.scrollToLine(0);
    expect(api.requestAttachmentCheckpoint).toHaveBeenLastCalledWith({ attachment_id: next, history_rows: 1024 });
  });

  it("does not grow history for a wheel action handled by a full-screen program", async () => {
    const { result } = renderHook(() => useAttachment(renderer));
    await act(async () => { await result.current.connect(first); });
    const id = result.current.state.attachment_id!;
    const initial = withHistoryManifest(checkpoint(id, "\x1b[?1049h\x1b[?1000happ"));
    initial.history_manifest!.deferred_rows = "100";
    await emit(initial);
    await emit(syncedHistory(initial));
    await waitFor(() => expect(result.current.state.history_loading).toBe(false));
    expect(visibleTerminal().terminal.buffer.active.type).toBe("alternate");
    fireEvent.wheel(visibleTerminal().container, { deltaY: -120 });
    expect(api.requestAttachmentCheckpoint).not.toHaveBeenCalled();
  });
});

describe("live output observation", () => {
  it.each(["raw", "repaint"] as const)("keeps hidden progress separate from the %s renderer cursor until catch-up", async (kind) => {
    const observe = vi.fn<(update: PaneUpdate) => void>();
    const { result, rerender } = renderHook((hidden) =>
      useAttachment(renderer, false, observe, undefined, hidden ? "state" : "stream"), { initialProps: true });
    await act(async () => { await result.current.connect(first); });
    const attachment_id = result.current.state.attachment_id!;
    await emit(checkpoint(attachment_id, "start", "0"));
    const text = "\r\x1b[2Kprogress 42";
    const sequence_end = String(kind === "repaint" ? 120 : text.length);
    const activity: HiddenActivityEvent = { event_type: "hidden_activity", attachment_id, sequence_end, region: null, lines: [] };
    const write = renderer.write.bind(renderer);
    let finish!: () => void;
    const paused = new Promise<void>((resolve) => { finish = resolve; });
    const parser = vi.spyOn(renderer, "write").mockImplementationOnce(async (...args) => {
      await paused;
      await write(...args);
    });
    observe.mockClear();
    api.acknowledgeAttachmentEvent.mockClear();
    await emit(activity);
    expect(observe).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ unread: true }));
    expect(parser).not.toHaveBeenCalled();
    expect(renderer.resumeSequence()).toBe("0");
    expect(line(visibleTerminal().terminal)).toBe("start");
    expect(api.acknowledgeAttachmentEvent).not.toHaveBeenCalled();
    rerender(false);
    await act(async () => { channels.get(attachment_id)!({ event_type: "renderer_catch_up", attachment_id,
      event_id: "batch", sequence_start: "0", sequence_end, data_base64: btoa(text) }); });
    expect(parser).toHaveBeenCalledExactlyOnceWith(expect.any(Uint8Array), sequence_end, "0", kind);
    expect(api.acknowledgeAttachmentEvent).not.toHaveBeenCalled();
    await act(async () => finish());
    await waitFor(() => expect(api.acknowledgeAttachmentEvent).toHaveBeenCalledExactlyOnceWith({ attachment_id, event_id: "batch" }));
    expect(renderer.resumeSequence()).toBe(sequence_end);
    expect(line(visibleTerminal().terminal)).toBe("progress 42");
    await emit(activity);
    expect(observe).toHaveBeenCalledOnce();
    await emit(output(attachment_id, Number(sequence_end), "!"));
    expect(observe).toHaveBeenCalledTimes(2);
    expect(line(visibleTerminal().terminal)).toBe("progress 42!");
  });

  it("samples the new app if reveal overtakes its first region request", async () => {
    const observe = vi.fn<(update: PaneUpdate) => void>();
    const { result } = renderHook(() => useAttachment(renderer, false, observe, undefined, "state"));
    await act(async () => { await result.current.connect(first); });
    const attachment_id = result.current.state.attachment_id!;
    await emit(checkpoint(attachment_id, "", "0"));
    const text = "Building [==>  ] 5/10";
    const sequence_end = String(text.length);
    await emit({ event_type: "shell_state_changed", attachment_id,
      shell_state: { ...result.current.state.shell_state!, foreground_process_name: "cargo", revision: "1", observed_sequence: sequence_end } });
    await emit({ event_type: "hidden_activity", attachment_id, sequence_end, region: null, lines: [] });
    await emit({ event_type: "renderer_catch_up", attachment_id, event_id: "batch",
      sequence_start: "0", sequence_end, data_base64: btoa(text) });
    await waitFor(() => expect(observe.mock.lastCall?.[0].activity).toMatchObject({ kind: "progress", percent: 50 }));
    expect(observe).not.toHaveBeenCalledWith(expect.objectContaining({ unread: true }));
  });

  it("observes the final rendered rows when catch-up overtakes the native sampling timer", async () => {
    const observe = vi.fn<(update: PaneUpdate) => void>();
    const { result } = renderHook(() => useAttachment(renderer, false, observe, undefined, "state"));
    await act(async () => { await result.current.connect(first); });
    const attachment_id = result.current.state.attachment_id!;
    await emit(checkpoint(attachment_id, "", "0"));
    await emit({ event_type: "shell_state_changed", attachment_id,
      shell_state: { ...result.current.state.shell_state!, foreground_process_name: "codex", revision: "1", observed_sequence: "90" } });
    await emit({ event_type: "hidden_activity", attachment_id, sequence_end: "90", region: "footer",
      lines: ["old", "Working (1s • esc to interrupt)"] });
    expect(observe.mock.lastCall?.[0].activity).toMatchObject({ kind: "running" });
    await emit({ event_type: "hidden_activity", attachment_id, sequence_end: "100", region: "footer", lines: [1, ""] });
    expect(observe.mock.lastCall?.[0].activity).toMatchObject({ kind: "running" });
    await emit({ event_type: "renderer_catch_up", attachment_id, event_id: "batch",
      sequence_start: "0", sequence_end: "120", data_base64: btoa("Ready") });
    await waitFor(() => expect(observe.mock.lastCall?.[0]).toMatchObject({ activity: null, unread: true }));
    expect(renderer.resumeSequence()).toBe("120");
  });

  it("orders daemon program status with replay and never claims completion twice", async () => {
    const open = api.openAttachment.getMockImplementation()!;
    const replay = "\x1b]7501;state=working:app=codex\x07";
    const head = replay.length;
    api.openAttachment.mockImplementationOnce(async (...args) => {
      const response = await open(...args);
      const { attached } = response;
      return { ...response, attached: {
        ...attached, session: { ...attached.session, next_sequence: String(head) },
        shell_state: { ...attached.shell_state, observed_sequence: String(head), revision: "1",
          program_status: { completion_count: 3, records: [{ app: "deploy", state: "working", progress: 12 }] } },
      } };
    });
    const observe = vi.fn<(update: PaneUpdate) => void>();
    const { result } = renderHook(() => useAttachment(renderer, false, observe));
    await act(async () => { await result.current.connect(first); });
    const attachment_id = result.current.state.attachment_id!;
    await emit(checkpoint(attachment_id, "", "0"));
    expect(observe).not.toHaveBeenCalled();
    await emit(output(attachment_id, 0, replay));
    expect(observe.mock.lastCall?.[0].activity).toMatchObject({ kind: "progress", name: "deploy", percent: 12 });
    expect(observe.mock.calls.some(([update]) => update.activity?.name === "Codex")).toBe(false);
    const shell = result.current.state.shell_state!;
    await emit({ event_type: "shell_state_changed", attachment_id, shell_state: {
      ...shell, revision: "2", observed_sequence: String(head + 1),
      program_status: { completion_count: 4, records: [{ app: "deploy", state: "done" }] },
    } });
    expect(observe).not.toHaveBeenCalledWith(expect.objectContaining({ unread: true }));
    await emit(output(attachment_id, head, "."));
    expect(observe.mock.lastCall?.[0]).toMatchObject({ activity: null, unread: true });
    await emit({ event_type: "shell_state_changed", attachment_id, shell_state: {
      ...result.current.state.shell_state!, revision: "3", cwd: "/tmp",
    } });
    expect(observe.mock.calls.filter(([u]) => u.unread)).toHaveLength(1);
  });

  it("follows a self-identifying Codex signal without shell metadata and skips replay on activation", async () => {
    const observe = vi.fn<(update: PaneUpdate) => void>();
    const { result, rerender } = renderHook((hidden) =>
      useAttachment(renderer, false, observe, undefined, hidden ? "state" : "stream"), { initialProps: true });
    await act(async () => { await result.current.connect(first); });
    const attachment_id = result.current.state.attachment_id!;
    await emit(checkpoint(attachment_id, "", "0"));
    const working = "\x1b]7501;app=codex:state=working\x07";
    await emit(output(attachment_id, 0, working));
    expect(api.setAttachmentDeliveryMode).toHaveBeenLastCalledWith({ attachment_id, mode: "state", activity_region: "footer" });
    expect(observe.mock.lastCall?.[0].activity).toMatchObject({ kind: "running" });
    await emit({ event_type: "shell_state_changed", attachment_id,
      shell_state: { ...result.current.state.shell_state!, revision: "1", observed_sequence: String(working.length), cwd: "/project" } });
    expect(observe.mock.lastCall?.[0].activity).toMatchObject({ kind: "running" });
    const lines = ["• Queued follow-up inputs", "? 1 question", "shift+← to answer", "› "];
    const data = new TextEncoder().encode(lines.join("\r\n"));
    const sequence_end = String(working.length + data.length);
    await emit({ event_type: "hidden_activity", attachment_id, sequence_end, region: "footer", lines });
    await waitFor(() => expect(observe.mock.lastCall?.[0].activity).toMatchObject({ kind: "attention", reason: "question" }));

    const hints = vi.spyOn(renderer.activitySource()!, "takeHints");
    observe.mockClear();
    rerender(false);
    await emit({ event_type: "renderer_catch_up", attachment_id, event_id: "batch",
      sequence_start: String(working.length), sequence_end, data_base64: encodeBase64(data) });
    expect(hints).not.toHaveBeenCalled();
    expect(observe).not.toHaveBeenCalled();
    await emit(output(attachment_id, Number(sequence_end), "\x1b]7501;app=codex:state=clear\x07"));
    expect(hints).toHaveBeenCalledOnce();
    expect(observe.mock.lastCall?.[0].activity).toBeNull();
    rerender(true);
    expect(api.setAttachmentDeliveryMode).toHaveBeenLastCalledWith({ attachment_id, mode: "state" });
  });

  it("routes hidden screen samples to the current app at the matching shell boundary", async () => {
    const observe = vi.fn<(update: PaneUpdate) => void>();
    const { result, rerender } = renderHook((hidden) =>
      useAttachment(renderer, false, observe, undefined, hidden ? "state" : "stream"), { initialProps: true });
    await act(async () => { await result.current.connect(first); });
    const attachment_id = result.current.state.attachment_id!;
    await emit(checkpoint(attachment_id, "CPU [1%]", "0"));
    const shell = (foreground_process_name: string, revision: string, observed_sequence: string) =>
      emit({ event_type: "shell_state_changed", attachment_id,
        shell_state: { ...result.current.state.shell_state!, foreground_process_name, revision, observed_sequence } });
    const sample = (sequence_end: string, region: HiddenActivityEvent["region"], lines: string[]) =>
      emit({ event_type: "hidden_activity", attachment_id, sequence_end, region, lines });

    await shell("cargo", "1", "4");
    expect(api.setAttachmentDeliveryMode).toHaveBeenCalledExactlyOnceWith({ attachment_id, mode: "state" });
    await sample("4", null, []);
    expect(result.current.state.shell_state?.foreground_process_name).toBe("cargo");
    expect(api.setAttachmentDeliveryMode).toHaveBeenLastCalledWith({ attachment_id, mode: "state", activity_region: "cursor" });
    await sample("4", "cursor", ["Building [==>  ] 5/10"]);
    expect(observe.mock.lastCall?.[0].activity).toMatchObject({ kind: "progress", percent: 50 });

    await shell("htop", "2", "4");
    expect(api.setAttachmentDeliveryMode).toHaveBeenLastCalledWith({ attachment_id, mode: "state", activity_region: "header" });
    await sample("4", "header", ["CPU [72%]"]);
    expect(observe.mock.lastCall?.[0].activity).toMatchObject({ kind: "metric", samples: [72] });
    await shell("codex", "3", "12");
    await sample("12", "header", ["CPU [3%]"]);
    expect(api.setAttachmentDeliveryMode).toHaveBeenLastCalledWith({ attachment_id, mode: "state", activity_region: "footer" });
    await sample("12", "footer", ["• Queued follow-up inputs", "? 1 question", "shift+← to answer", "› "]);
    expect(observe.mock.lastCall?.[0].activity).toMatchObject({ kind: "attention", reason: "question" });
    await sample("10", "footer", ["Working (2s • esc to interrupt)"]);
    expect(observe.mock.lastCall?.[0].activity).toMatchObject({ kind: "attention", reason: "question" });
    expect(observe).not.toHaveBeenCalledWith(expect.objectContaining({ unread: true }));
    expect(renderer.resumeSequence()).toBe("0");
    rerender(false);
    expect(api.setAttachmentDeliveryMode).toHaveBeenLastCalledWith({ attachment_id, mode: "stream" });
    await emit({ event_type: "renderer_catch_up", attachment_id, event_id: "catch",
      sequence_start: "0", sequence_end: "12", data_base64: btoa("hello world!") });
    await emit(output(attachment_id, 12, "\x1b]7501;app=codex:state=blocked:kind=permission\x07"));
    expect(observe.mock.lastCall?.[0].activity).toMatchObject({ kind: "attention", reason: "approval" });
  });

  it("reports activity and acknowledges a screen delta at its original position only after parsing", async () => {
    const observe = vi.fn();
    const { result } = renderHook(() => useAttachment(renderer, false, observe, undefined, "state"));
    await act(async () => { await result.current.connect(first); });
    const attachment_id = result.current.state.attachment_id!;
    await emit(checkpoint(attachment_id, "start", "0"));
    observe.mockClear();
    api.acknowledgeAttachmentEvent.mockClear();
    let release!: () => void;
    const blocked = new Promise<void>((resolve) => { release = resolve; });
    const write = renderer.write.bind(renderer);
    const parser = vi.spyOn(renderer, "write").mockImplementationOnce(async (...args) => {
      await blocked;
      await write(...args);
    });
    await act(async () => { channels.get(attachment_id)!({ event_type: "advance", kind: "repaint", attachment_id,
      event_id: "delta", sequence_start: "0", sequence_end: "150", data_base64: btoa("\r\x1b[2Kprogress 42") }); });
    expect(parser).toHaveBeenCalledOnce();
    expect(api.acknowledgeAttachmentEvent).not.toHaveBeenCalled();
    expect(observe).not.toHaveBeenCalled();
    await act(async () => { release(); });
    await waitFor(() => expect(api.acknowledgeAttachmentEvent).toHaveBeenCalledWith({ attachment_id, event_id: "delta" }));
    expect(renderer.resumeSequence()).toBe("150");
    expect(line(visibleTerminal().terminal)).toBe("progress 42");
    expect(observe).toHaveBeenCalledOnce();
    await emit(output(attachment_id, 150, "?"));
    expect(renderer.resumeSequence()).toBe("151");
    expect(line(visibleTerminal().terminal)).toBe("progress 42?");
  });

  it("returns to streaming on input even with a background mode request still pending", async () => {
    let finish!: () => void;
    api.setAttachmentDeliveryMode.mockReturnValueOnce(new Promise<void>((resolve) => { finish = resolve; }));
    const { result } = renderHook(() => useAttachment(renderer, false, undefined, undefined, "state"));
    await act(async () => { await result.current.connect(first); });
    const attachment_id = result.current.state.attachment_id!;
    expect(api.setAttachmentDeliveryMode).toHaveBeenCalledExactlyOnceWith({ attachment_id, mode: "state" });
    act(() => { result.current.handleInput(new TextEncoder().encode("x")); });
    expect(api.sendInput).toHaveBeenCalledWith({ attachment_id, data_base64: btoa("x") });
    expect(api.setAttachmentDeliveryMode).toHaveBeenCalledOnce();
    await act(async () => { finish(); });
    expect(api.setAttachmentDeliveryMode).toHaveBeenLastCalledWith({ attachment_id, mode: "stream" });
  });

  it("keeps Codex attention through split writes and restores the underlying turn after a dialog", async () => {
    const observe = vi.fn<(update: PaneUpdate) => void>();
    const { result } = renderHook(() => useAttachment(renderer, false, observe));
    await act(async () => { await result.current.connect(first); });
    let sequence = 0;
    const write = async (text: string) => {
      await emit(output(result.current.state.attachment_id!, sequence, text));
      sequence += text.length;
    };
    const osc = (msg: string) => "\x1b]7501;" + msg + "\x07";
    await write(osc("state=working:app=codex"));
    await write("\x1b]7501;state=blocked:app=codex:kind=ques");
    await write("tion\x07");
    expect(observe.mock.lastCall?.[0].activity).toMatchObject({ kind: "attention", reason: "question" });
    await write(osc("state=blocked:app=codex:id=startup/trust:kind=permission"));
    expect(observe.mock.lastCall?.[0].activity).toMatchObject({ kind: "attention", reason: "approval" });
    await write(osc("state=clear:id=startup/trust") + osc("state=blocked:app=codex:kind=auth"));
    expect(observe.mock.lastCall?.[0].activity).toMatchObject({ kind: "attention", reason: "other" });
    await write(osc("state=working:app=codex"));
    expect(observe.mock.lastCall?.[0].activity).toEqual({ kind: "running", extension_id: "codex", name: "Codex" });
    expect(observe).not.toHaveBeenCalledWith(expect.objectContaining({ unread: true }));
  });

  it.each(["live", "replayed"])("tracks split %s Codex status messages in a background terminal", async (source) => {
    const working = "\x1b]7501;state=working:app=codex\x1b\\";
    const redraw = "\rUpdating...";
    const done = "\x1b]7501;state=done:app=codex\x07";
    const head = source === "live" ? 0 : working.length + redraw.length + done.length;
    const original_open = api.openAttachment.getMockImplementation()!;
    api.openAttachment.mockImplementationOnce(async (...args) => {
      const response = await original_open(...args);
      const { attached } = response;
      return { ...response, attached: {
        ...attached,
        session: { ...attached.session, next_sequence: String(head) },
        shell_state: { ...attached.shell_state, foreground_process_name: "codex" },
      } };
    });
    renderer.selectSession(second);
    const background = renderer.sessionRenderer(first);
    const observe = vi.fn<(update: PaneUpdate) => void>();
    const { result } = renderHook(() => useAttachment(background, false, observe));
    await act(async () => { await result.current.connect(first); });
    let sequence = 0;
    const write = async (text: string) => {
      await emit(output(result.current.state.attachment_id!, sequence, text));
      sequence += text.length;
    };

    // Split inside both OSC payloads, one terminated by ST and one by BEL.
    const app_split = working.indexOf("codex") + 2;
    const state_split = done.indexOf("done") + 2;
    await write(working.slice(0, app_split));
    expect(observe).not.toHaveBeenCalledWith(expect.objectContaining({ activity: { kind: "running", extension_id: "codex", name: "Codex" } }));
    await write(working.slice(app_split));
    await write(redraw);
    await write(done.slice(0, state_split));
    expect(observe).toHaveBeenLastCalledWith(expect.objectContaining({ activity: { kind: "running", extension_id: "codex", name: "Codex" }, unread: false }));
    expect(observe).not.toHaveBeenCalledWith(expect.objectContaining({ unread: true }));

    await write(done.slice(state_split));
    expect(observe).toHaveBeenLastCalledWith(expect.objectContaining({ activity: null }));
    expect(observe.mock.lastCall?.[0].unread === true).toBe(source === "live");
    // A repeated status past the replay head cannot create a new completion.
    await write(done);
    expect(observe.mock.calls.filter(([update]) => update.unread)).toHaveLength(source === "live" ? 1 : 0);
    // A short new turn can fit in a single frame, including the return to idle.
    await write(working + done + "\x1b]7501;state=idle:app=codex\x07");
    expect(observe).toHaveBeenLastCalledWith(expect.objectContaining({ unread: true }));
    await write(done);
    expect(observe.mock.calls.filter(([update]) => update.unread)).toHaveLength(source === "live" ? 2 : 1);
  });

  it("skips queued raw replay and history while reporting new output past the attach head", async () => {
    const original_open = api.openAttachment.getMockImplementation()!;
    let initial!: ReplaceEvent;
    api.openAttachment.mockImplementationOnce(async (request: OpenAttachmentRequest, on_event: (event: AttachmentEvent) => void) => {
      const response = await original_open(request, on_event);
      const { attached } = response;
      initial = withHistoryManifest(checkpoint(attached.attachment_id, "screen"));
      on_event(initial);
      on_event(output(attached.attachment_id, 0, "startup"));
      return { ...response, attached: { ...attached, session: { ...attached.session, next_sequence: "7" } } };
    });
    const on_live_output = vi.fn();
    const { result } = renderHook(() => useAttachment(renderer, false, on_live_output));
    await act(async () => { await result.current.connect(first); });
    await waitFor(() => expect(api.acknowledgeAttachmentEvent).toHaveBeenCalledTimes(2));
    expect(renderer.resumeSequence()).toBe("7");
    expect(on_live_output).not.toHaveBeenCalled();

    await emit(syncedHistory(initial));
    await waitFor(() => expect(result.current.state.history_loading).toBe(false));
    const { attachment_id } = initial;
    await emit({ event_type: "lease_status", attachment_id, lease: "input", status: { held: true, owned_by_client: true } });
    expect(on_live_output).not.toHaveBeenCalled();

    await emit(output(attachment_id, 7, "fresh"));
    expect(on_live_output).toHaveBeenCalledOnce();
    await emit(output(attachment_id, 12, ""));
    expect(on_live_output).toHaveBeenCalledOnce();
  });

  it("sets a new raw-replay fence on reconnect and uses the latest observer", async () => {
    const original_open = api.openAttachment.getMockImplementation()!;
    const original_observer = vi.fn();
    const observer = vi.fn();
    const { result, rerender } = renderHook(({ notify }) => useAttachment(renderer, false, notify), {
      initialProps: { notify: original_observer },
    });
    await act(async () => { await result.current.connect(first); });
    const original_id = result.current.state.attachment_id!;
    await emit(output(original_id, 0, "old"));
    expect(original_observer).toHaveBeenCalledOnce();
    rerender({ notify: observer });

    api.openAttachment.mockImplementationOnce(async (...args) => {
      const response = await original_open(...args);
      return {
        ...response,
        attached: { ...response.attached, session: { ...response.attached.session, next_sequence: "6" } },
      };
    });
    await act(async () => { await result.current.reconnect(); });
    const { attachment_id } = result.current.state;
    expect(attachment_id).not.toBe(original_id);
    expect(api.openAttachment).toHaveBeenCalledTimes(2);
    await emit(output(attachment_id!, 3, "old"));
    expect(observer).not.toHaveBeenCalled();
    await emit(output(attachment_id!, 6, "new"));
    expect(observer).toHaveBeenCalledOnce();
    expect(original_observer).toHaveBeenCalledOnce();
  });

  it("allows acknowledgements to complete even if the output observer throws", async () => {
    const on_live_output = vi.fn(() => { throw new Error("Tab indicator failed"); });
    const { result } = renderHook(() => useAttachment(renderer, false, on_live_output));
    await act(async () => { await result.current.connect(first); });
    const attachment_id = result.current.state.attachment_id!;
    await emit(output(attachment_id, 0, "new"));
    expect(result.current.state).toMatchObject({ phase: "attached", has_applied_content: true });
    expect(renderer.resumeSequence()).toBe("3");
    await emit(output(attachment_id, 3, "er"));
    expect(result.current.state.phase).toBe("attached");
    expect(renderer.resumeSequence()).toBe("5");
    expect(on_live_output).toHaveBeenCalledTimes(2);
  });

  it("publishes pending shell changes only after acknowledging the observed output", async () => {
    const { result } = renderHook(() => useAttachment(renderer));
    await act(async () => { await result.current.connect(first); });
    const attachment_id = result.current.state.attachment_id!;
    await emit(checkpoint(attachment_id, "start", "0"));
    const initial = result.current.state;
    expect(initial.has_applied_content).toBe(true);
    const pending = { ...initial.shell_state!, revision: "1", observed_sequence: "2", running_command: "cargo build" };
    await emit({ event_type: "shell_state_changed", attachment_id, shell_state: pending });
    await emit(output(attachment_id, 0, "a"));
    expect(result.current.state).toBe(initial);

    let acknowledge!: () => void;
    api.acknowledgeAttachmentEvent.mockImplementationOnce(() => new Promise<void>((resolve) => { acknowledge = resolve; }));
    await emit(output(attachment_id, 1, "b"));
    expect(renderer.resumeSequence()).toBe("2");
    expect(result.current.state).toBe(initial);
    await act(async () => { acknowledge(); });
    expect(result.current.state.shell_state).toEqual(pending);

    // Further progress is private to the stream, but a later report can see it.
    const updated = result.current.state;
    await emit(output(attachment_id, 2, "c"));
    expect(result.current.state).toBe(updated);
    const latest = { ...pending, revision: "2", observed_sequence: "3", running_command: "cargo test" };
    await emit({ event_type: "shell_state_changed", attachment_id, shell_state: latest });
    expect(result.current.state.shell_state).toEqual(latest);
  });

  it("does not report an output write that finishes after its attachment is retired", async () => {
    let finish!: () => void;
    const write = vi.spyOn(renderer, "write").mockImplementationOnce(
      () => new Promise<void>((resolve) => { finish = resolve; }),
    );
    const on_live_output = vi.fn();
    const { result } = renderHook(() => useAttachment(renderer, false, on_live_output));
    await act(async () => { await result.current.connect(first); });
    const attachment_id = result.current.state.attachment_id!;
    await act(async () => { channels.get(attachment_id)!(output(attachment_id, 0, "old")); });
    expect(write).toHaveBeenCalledOnce();
    await act(async () => { await result.current.detach(); });
    await act(async () => { finish(); });
    expect(on_live_output).not.toHaveBeenCalled();
    expect(api.acknowledgeAttachmentEvent).not.toHaveBeenCalled();
  });
});

it("records primary and secondary pane receipt and statistics while rendering acknowledgements are stalled", async () => {
  const store = new TerminalStatisticsStore();
  const pane_container = document.createElement("div");
  document.body.append(pane_container);
  const pane_renderer = new XtermRenderer(pane_container, () => {}, size);
  pane_renderers.push(pane_renderer);
  const primary_renderer = renderer.sessionRenderer(first);
  let release!: () => void;
  const stalled = new Promise<void>((resolve) => { release = resolve; });
  api.acknowledgeAttachmentEvent.mockImplementation(() => stalled);
  const { result, unmount } = renderHook(() => ({ primary: useAttachment(primary_renderer), secondary: useAttachment(pane_renderer) }), {
    wrapper: ({ children }: { children: ReactNode }) => <TerminalStatisticsProvider store={store}>{children}</TerminalStatisticsProvider>,
  });
  try {
    await act(async () => { await result.current.primary.connect(first); await result.current.secondary.connect(second); });
    const primary_id = result.current.primary.state.attachment_id!;
    const secondary_id = result.current.secondary.state.attachment_id!;
    await act(async () => { channels.get(primary_id)!(checkpoint(primary_id, "first")); });
    await waitFor(() => expect(api.acknowledgeAttachmentEvent).toHaveBeenCalled());
    act(() => {
      channels.get(primary_id)!({ event_type: "advance", kind: "raw", attachment_id: primary_id, event_id: "queued", sequence_start: "0", sequence_end: "1", data_base64: "eA==" });
      channels.get(secondary_id)!({ event_type: "lease_status", attachment_id: secondary_id, lease: "input", status: { held: true, owned_by_client: true } });
      channels.get(primary_id)!({ event_type: "session_observed", attachment_id: primary_id, last_seen_at_ms: Date.now() });
      for (const attachment_id of [primary_id, secondary_id]) channels.get(attachment_id)!({
        event_type: "attachment_statistics", attachment_id, uploaded_bytes: "100", downloaded_bytes: "200", round_trip_ms: 5,
        event_lag_ms: 30, pending_events: 1, history_session_id: attachment_id === primary_id ? first.session_id : second.session_id, history_retained_bytes: "1000",
      });
      store.tick();
    });
    expect(store.snapshot(first)).toMatchObject({ events_received: 3n, uploaded_bytes: 200n, downloaded_bytes: 400n, history_retained_bytes: 1000n, round_trip_ms: 5, event_lag_ms: 30 });
    expect(result.current.primary.state.has_applied_content).toBe(false);
    expect(api.acknowledgeAttachmentEvent).toHaveBeenCalledTimes(1);
  } finally {
    await act(async () => { release(); });
    unmount();
    pane_container.remove();
  }
});

it("counts an event at receipt before the open response releases pending events", async () => {
  const store = new TerminalStatisticsStore();
  const scoped = renderer.sessionRenderer(first);
  const original_open = api.openAttachment.getMockImplementation()!;
  let release!: () => void;
  const opening = new Promise<void>((resolve) => { release = resolve; });
  api.openAttachment.mockImplementationOnce(async (request: OpenAttachmentRequest, on_event: (event: AttachmentEvent) => void) => {
    const result = await original_open(request, on_event);
    on_event(checkpoint(result.attached.attachment_id, "early output"));
    await opening;
    return result;
  });
  const { result, unmount } = renderHook(() => useAttachment(scoped), {
    wrapper: ({ children }: { children: ReactNode }) => <TerminalStatisticsProvider store={store}>{children}</TerminalStatisticsProvider>,
  });
  let connected!: Promise<void>;
  try {
    act(() => { connected = result.current.connect(first); });
    await waitFor(() => expect(store.snapshot(first).events_received).toBe(1n));
    expect(api.acknowledgeAttachmentEvent).not.toHaveBeenCalled();
    await act(async () => { release(); await connected; });
    await waitFor(() => expect(api.acknowledgeAttachmentEvent).toHaveBeenCalled());
    expect(store.snapshot(first).events_received).toBe(1n);
  } finally {
    release();
    unmount();
  }
});

class TestPointerEvent extends MouseEvent {
  readonly pointerId: number;
  readonly isPrimary: boolean;
  constructor(type: string, options: PointerEventInit = {}) {
    super(type, options);
    this.pointerId = options.pointerId ?? 1;
    this.isPrimary = options.isPrimary ?? true;
  }
}

const sibling = { ...first, terminal_id: "sibling-terminal" };
function dividerView(position = 40, revision = "1"): SessionView {
  return {
    session_id: first.session_id, session_name: first.name, view_id: first.view_id!, revision,
    canvas_size: size, zoomed_terminal_id: null,
    layout: { kind: "split", axis: "horizontal", weights: [position, 79 - position], children: [
      { kind: "terminal", terminal_id: first.terminal_id! }, { kind: "terminal", terminal_id: sibling.terminal_id! },
    ] },
    panes: [{ terminal_id: first.terminal_id!, left: 0, top: 0, columns: position, rows: 24 },
      { terminal_id: sibling.terminal_id!, left: position + 1, top: 0, columns: 79 - position, rows: 24 }],
    terminals: [first, sibling].map((session) => ({ terminal_id: session.terminal_id!, name: session.name,
      terminal_size: size, next_sequence: "0" })),
  };
}

interface DividerAttachments {
  owner?: AttachmentActions;
  observer?: AttachmentActions;
}

function DividerAttachmentFixture({ actions, observer_renderer }: {
  actions: DividerAttachments; observer_renderer: XtermRenderer;
}) {
  const owner = useAttachment(renderer, true);
  const observer = useAttachment(observer_renderer);
  actions.owner = owner;
  actions.observer = observer;
  useAttachmentNotifications(owner);
  useAttachmentNotifications(observer);
  const [view, setView] = useState(dividerView);
  const [busy, setBusy] = useState(false);
  const busy_ref = useRef(false);
  const [error, setError] = useState<DisplayText | null>(null);
  return <div>
    <output data-testid="divider-busy">{String(busy)}</output>
    <output data-testid="divider-geometry">{view.panes[0].columns}</output>
    {error && <div role="alert">{formatText("en", error)}</div>}
    <ViewDividers session={owner.state.session} view={view} cell={{ width: 8, height: 16 }}
      on_resume={() => {}}
      enabled={owner.state.phase === "attached"} can_begin={() => !busy_ref.current}
      on_busy={(next) => { busy_ref.current = next; setBusy(next); }} on_error={setError} on_confirm={setView} />
  </div>;
}

describe("divider ownership through live attachments", () => {
  let captured: WeakMap<HTMLElement, number>;
  let observer_container: HTMLElement;
  beforeEach(() => {
    captured = new WeakMap();
    vi.stubGlobal("PointerEvent", TestPointerEvent);
    Object.defineProperty(HTMLElement.prototype, "setPointerCapture", { configurable: true,
      value(this: HTMLElement, pointer_id: number) { captured.set(this, pointer_id); } });
    Object.defineProperty(HTMLElement.prototype, "hasPointerCapture", { configurable: true,
      value(this: HTMLElement, pointer_id: number) { return captured.get(this) === pointer_id; } });
    Object.defineProperty(HTMLElement.prototype, "releasePointerCapture", { configurable: true,
      value(this: HTMLElement) { captured.delete(this); } });
    observer_container = document.createElement("div");
    document.body.append(observer_container);
  });
  afterEach(() => {
    observer_container.remove();
    for (const method of ["setPointerCapture", "hasPointerCapture", "releasePointerCapture"]) {
      Reflect.deleteProperty(HTMLElement.prototype, method);
    }
  });

  async function connectFixture(owned: boolean, held = false, auto_resize = false) {
    const open = api.openAttachment.getMockImplementation()!;
    api.openAttachment.mockImplementation(async (...args) => {
      const response = await open(...args);
      const is_observer = args[0].session === sibling.terminal_id;
      response.attached.session = is_observer ? sibling : first;
      response.attached.layout_lease = { held: held || owned && is_observer, owned_by_client: false };
      return response;
    });
    const observer_renderer = new XtermRenderer(observer_container, () => undefined, size);
    pane_renderers.push(observer_renderer);
    const actions: DividerAttachments = {};
    const store = new NotificationStore();
    render(<NotificationProvider store={store}>
      <DividerAttachmentFixture actions={actions} observer_renderer={observer_renderer} />
    </NotificationProvider>);
    await act(async () => { await actions.owner!.connect(first, { ...(auto_resize ? {} : { resize_with_window: false }), resize_control: owned }); });
    if (owned) await emit({ event_type: "lease_status", attachment_id: actions.owner!.state.attachment_id!,
      lease: "layout", status: { held: true, owned_by_client: true } });
    await act(async () => { await actions.observer!.connect(sibling, { resize_with_window: false, terminal_id: sibling.terminal_id }); });
    return { actions, store };
  }

  it("defers pending default auto sizing through a held divider drag and resumes the newest canvas afterward", async () => {
    let measure!: (dimensions: { columns: number; rows: number }) => void;
    vi.spyOn(renderer, "observeDimensions").mockImplementation((listener) => { measure = listener; return () => {}; });
    const { actions } = await connectFixture(true, false, true);
    const owner_id = actions.owner!.state.attachment_id!;
    expect(actions.owner!.state.resize_with_window).toBe(true);
    const handle = screen.getByRole("separator");
    // This proposal is already in the owner's 80ms queue when the drag begins.
    act(() => measure({ columns: 79, rows: 24 }));
    fireEvent.pointerDown(handle, { pointerId: 1, button: 0, clientX: 324, clientY: 100 });
    fireEvent.pointerMove(handle, { pointerId: 1, clientX: 332, clientY: 100 });
    await waitFor(() => expect(api.resizeAttachmentDivider).toHaveBeenCalledTimes(1));
    const next = dividerView(41, "2");
    const request_id = api.resizeAttachmentDivider.mock.lastCall![0].request_id;
    await emit({ event_type: "pane_resize_result", attachment_id: owner_id, request_id, view: next, error: null });
    await emit({ event_type: "view_changed", attachment_id: owner_id, view: next });
    const resized_checkpoint = checkpoint(owner_id, "resized shell");
    resized_checkpoint.checkpoint.terminal_size = { ...size, columns: 41 };
    await emit(resized_checkpoint);
    act(() => { measure({ columns: 81, rows: 24 }); measure({ columns: 82, rows: 25 }); });
    await act(async () => { await new Promise((resolve) => setTimeout(resolve, 110)); });
    expect(captured.get(handle)).toBe(1);
    expect(api.resizeAttachment).not.toHaveBeenCalled();
    expect(actions.owner!.state).toMatchObject({ resize_with_window: true,
      layout_lease: { held: true, owned_by_client: true } });
    fireEvent.pointerUp(handle, { pointerId: 1, clientX: 332, clientY: 100 });
    expect(captured.has(handle)).toBe(false);
    await waitFor(() => expect(api.resizeAttachment).toHaveBeenCalledExactlyOnceWith({ attachment_id: owner_id,
      terminal_size: { ...size, columns: 82, rows: 25 } }));
    expect(api.releaseAttachmentLease).not.toHaveBeenCalled();
    expect(actions.owner!.state.resize_with_window).toBe(true);
  });

  it("keeps the local owner and observer stable when pointer capture begins and the first move is confirmed", async () => {
    const { actions, store } = await connectFixture(true);
    const owner_id = actions.owner!.state.attachment_id!;
    const observer_id = actions.observer!.state.attachment_id!;
    const input = container.querySelector("textarea")!;
    act(() => input.focus());
    expect(document.activeElement).toBe(input);
    const handle = screen.getByRole("separator");
    expect(handle.getAttribute("aria-disabled")).toBe("false");
    const expectStableAttachments = () => {
      expect(actions.owner!.state).toMatchObject({ phase: "attached", attachment_id: owner_id,
        layout_lease: { held: true, owned_by_client: true }, message: null });
      expect(actions.observer!.state).toMatchObject({ phase: "attached", attachment_id: observer_id,
        layout_lease: { held: true, owned_by_client: false }, message: null });
      expect(api.openAttachment).toHaveBeenCalledTimes(2);
      expect(api.acquireAttachmentLease).toHaveBeenCalledExactlyOnceWith({ attachment_id: owner_id, lease: "layout" });
      expect(api.releaseAttachmentLease).not.toHaveBeenCalled();
      expect(api.detachAttachment).not.toHaveBeenCalled();
      expect(store.snapshot().entries).toEqual([]);
      expect(document.activeElement).toBe(input);
      expect(container.querySelector("textarea")).toBe(input);
    };
    expect(fireEvent.pointerDown(handle, { pointerId: 1, button: 0, clientX: 324, clientY: 100 })).toBe(false);
    expect(captured.get(handle)).toBe(1);
    expect(api.resizeAttachmentDivider).not.toHaveBeenCalled();
    expectStableAttachments();
    fireEvent.pointerMove(handle, { pointerId: 1, clientX: 364, clientY: 100 });
    await waitFor(() => expect(api.resizeAttachmentDivider).toHaveBeenCalledTimes(1));
    expect(api.resizeAttachmentDivider).toHaveBeenCalledExactlyOnceWith({ attachment_id: owner_id,
      request_id: expect.any(String), view_id: first.view_id, expected_revision: "1", split_path: [], boundary: 0, position: 45 });
    expect(screen.getByTestId("divider-geometry").textContent).toBe("40");
    expectStableAttachments();
    const request_id = api.resizeAttachmentDivider.mock.lastCall![0].request_id;
    const next = dividerView(45, "2");
    await emit({ event_type: "pane_resize_result", attachment_id: owner_id, request_id, view: next, error: null });
    await emit({ event_type: "view_changed", attachment_id: observer_id, view: next });
    await emit({ event_type: "lease_status", attachment_id: owner_id, lease: "layout", notification: true,
      status: { held: true, owned_by_client: true } });
    await emit({ event_type: "lease_status", attachment_id: observer_id, lease: "layout", notification: true,
      status: { held: true, owned_by_client: false } });
    await waitFor(() => expect(screen.getByTestId("divider-geometry").textContent).toBe("45"));
    fireEvent.pointerUp(handle, { pointerId: 1, clientX: 364, clientY: 100 });
    expect(captured.has(handle)).toBe(false);
    expect(screen.getByTestId("divider-busy").textContent).toBe("false");
    expectStableAttachments();
  });

  it.each([false, true])("never acquires or steals layout control by starting a drag without a local owner (held=%s)", async (held) => {
    const { actions, store } = await connectFixture(false, held);
    const owner_id = actions.owner!.state.attachment_id;
    const observer_id = actions.observer!.state.attachment_id;
    const handle = screen.getByRole("separator");
    expect(handle.getAttribute("aria-disabled")).toBe("true");
    fireEvent.pointerDown(handle, { pointerId: 1, button: 0, clientX: 324, clientY: 100 });
    fireEvent.pointerMove(handle, { pointerId: 1, clientX: 364, clientY: 100 });
    fireEvent.pointerUp(handle, { pointerId: 1, clientX: 364, clientY: 100 });
    expect(screen.queryByRole("alert")).toBeNull();
    expect(handle.getAttribute("aria-description")).toBe(held
      ? "The current owner must release resize control first."
      : "Layout → Take resize control");
    expect(captured.has(handle)).toBe(false);
    expect(screen.getByTestId("divider-busy").textContent).toBe("false");
    expect(actions.owner!.state).toMatchObject({ phase: "attached", attachment_id: owner_id,
      layout_lease: { held, owned_by_client: false } });
    expect(actions.observer!.state).toMatchObject({ phase: "attached", attachment_id: observer_id,
      layout_lease: { held, owned_by_client: false } });
    expect(api.openAttachment).toHaveBeenCalledTimes(2);
    expect(api.acquireAttachmentLease).not.toHaveBeenCalled();
    expect(api.releaseAttachmentLease).not.toHaveBeenCalled();
    expect(api.resizeAttachmentDivider).not.toHaveBeenCalled();
    expect(api.detachAttachment).not.toHaveBeenCalled();
    expect(store.snapshot().entries).toEqual([]);
  });
});

describe("background history presentation", () => {
  it("updates an ownership notice when an external holder releases layout control", async () => {
    const open = api.openAttachment.getMockImplementation()!;
    api.openAttachment.mockImplementation(async (...args) => {
      const response = await open(...args);
      response.attached.layout_lease = { held: true, owned_by_client: false };
      return response;
    });
    const { result } = renderHook(() => useAttachment(renderer, true));
    await act(async () => { await result.current.connect(first); });
    expect(result.current.state.message).toEqual({ id: "attachment.resize_held" });
    await emit({ event_type: "lease_status", attachment_id: result.current.state.attachment_id!, lease: "layout", notification: true, status: { held: false, owned_by_client: false } });
    expect(result.current.state.message).toEqual({ id: "attachment.resize_available" });
    expect(api.acquireAttachmentLease).not.toHaveBeenCalled();
  });

  it.each([true, false])("reports local alias resize ownership without concealing action warnings (owner first=%s)", async (owner_first) => {
    const owner_renderer = new XtermRenderer(document.createElement("div"), () => undefined, size);
    pane_renderers.push(owner_renderer);
    const owner_session: SessionSummary = { ...first, target: { kind: "ssh", destination: "owner", host_id: "owner", remote_info: { remote_id: "verified-daemon", agent_version: "0.1.0" } } };
    const visible_session: SessionSummary = { ...owner_session, target: { ...owner_session.target, kind: "ssh", destination: "visible", host_id: "visible" } };
    const open = api.openAttachment.getMockImplementation()!;
    api.openAttachment.mockImplementation(async (...args) => {
      const response = await open(...args);
      response.attached.session = { ...first, target: args[0].target };
      response.attached.layout_lease = { held: args[0].target.destination === "visible", owned_by_client: false };
      return response;
    });
    const owner = renderHook(() => useAttachment(owner_renderer));
    async function acquireOwner() {
      await act(async () => { await owner.result.current.connect(owner_session, { resize_with_window: false, resize_control: true }); });
      await emit({ event_type: "lease_status", attachment_id: owner.result.current.state.attachment_id!, lease: "layout", status: { held: true, owned_by_client: true } });
    }
    if (owner_first) await acquireOwner();
    const store = new NotificationStore();
    const visible = renderHook(() => {
      const attachment = useAttachment(renderer, true);
      useAttachmentNotifications(attachment);
      return attachment;
    }, { wrapper: ({ children }: { children: ReactNode }) => <NotificationProvider store={store}>{children}</NotificationProvider> });
    await act(async () => { await visible.result.current.connect(visible_session); });
    if (!owner_first) {
      expect(visible.result.current.state.message).toEqual({ id: "attachment.resize_held" });
      expect(visible.result.current.state.message_kind).toBe("layout");
      expect(store.snapshot().entries).toEqual([]);
      await acquireOwner();
      expect(store.snapshot().entries).toEqual([]);
    } else {
      expect(store.snapshot().entries).toEqual([]);
    }
    expect(visible.result.current.state.layout_lease).toEqual({ held: true, owned_by_client: false });
    expect(visible.result.current.state.message).toBeNull();
    const message = "Could not acquire resize control: service timed out";
    await emit({ event_type: "server_error", attachment_id: visible.result.current.state.attachment_id!, code: "invalid_request", message });
    expect(visible.result.current.state.message).toBe(message);
    expect(store.snapshot().entries).toContainEqual(expect.objectContaining({ message, toast_visible: true, resolved_at: null }));
  });

  it.each([true, false])("forwards visible alias canvas measurements without pane geometry feedback (owner root=%s)", async (owner_root) => {
    const owner_renderer = new XtermRenderer(document.createElement("div"), () => undefined, size);
    pane_renderers.push(owner_renderer);
    vi.spyOn(owner_renderer, "proposeDimensions").mockReturnValue(null);
    vi.spyOn(owner_renderer, "observeDimensions").mockImplementation(() => () => {});
    let measure!: (dimensions: { columns: number; rows: number }) => void;
    vi.spyOn(renderer, "observeDimensions").mockImplementation((callback) => { measure = callback; return () => {}; });
    const owner_session: SessionSummary = { ...first, target: { kind: "ssh", destination: "owner", host_id: "owner", remote_info: { remote_id: "verified-daemon", agent_version: "0.1.0" } } };
    const visible_session: SessionSummary = { ...owner_session, target: { ...owner_session.target, kind: "ssh", destination: "visible", host_id: "visible" } };
    const open = api.openAttachment.getMockImplementation()!;
    api.openAttachment.mockImplementation(async (...args) => {
      const response = await open(...args);
      response.attached.session = { ...first, target: args[0].target };
      response.attached.layout_lease = { held: args[0].target.destination === "visible", owned_by_client: false };
      return response;
    });
    const owner = renderHook(() => useAttachment(owner_renderer, owner_root));
    await act(async () => { await owner.result.current.connect(owner_session, { resize_with_window: false, resize_control: true }); });
    const owner_id = owner.result.current.state.attachment_id!;
    await emit({ event_type: "lease_status", attachment_id: owner_id, lease: "layout", status: { held: true, owned_by_client: true } });
    const visible = renderHook((follow: boolean) => useAttachment(renderer, true, undefined, follow), { initialProps: false });
    await act(async () => { await visible.result.current.connect(visible_session); });
    expect(visible.result.current.state.layout_lease.owned_by_client).toBe(false);
    expect(visible.result.current.state.message).toBeNull();
    await act(async () => { await toggleSessionResizeWithWindow(visible_session, visible.result.current.state.attachment_id); });
    expect(api.acquireAttachmentLease.mock.lastCall![0].attachment_id).toBe(owner_id);
    await emit({ event_type: "lease_status", attachment_id: owner_id, lease: "layout", status: { held: true, owned_by_client: true } });
    // A deliberate local mode on the visible alias must survive a different
    // tab becoming the owner. Only Resize forwards measurements.
    expect(renderer.observeDimensions).not.toHaveBeenCalled();
    visible.rerender(true);
    await waitFor(() => expect(measure).toBeTypeOf("function"));
    act(() => measure({ columns: 110, rows: 40 }));
    await waitFor(() => expect(api.resizeAttachment).toHaveBeenLastCalledWith({ attachment_id: owner_id, terminal_size: { ...size, columns: 110, rows: 40 } }));
    act(() => measure({ columns: 120, rows: 44 }));
    await waitFor(() => expect(api.resizeAttachment).toHaveBeenLastCalledWith({ attachment_id: owner_id, terminal_size: { ...size, columns: 120, rows: 44 } }));
    expect(api.resizeAttachment.mock.calls.every(([request]) => request.attachment_id === owner_id)).toBe(true);
    expect(visible.result.current.state.resize_with_window).toBe(false);
    expect(owner.result.current.state.resize_with_window).toBe(true);
    const before_pane_geometry = api.resizeAttachment.mock.calls.length;
    await emit({ event_type: "pty_geometry_changed", attachment_id: owner_id, event_id: "pane-size", terminal_size: { ...size, columns: 40, rows: 44 }, observed_sequence: "0" });
    const pane_checkpoint = checkpoint(owner_id, "pane shell");
    pane_checkpoint.checkpoint.terminal_size = { ...size, columns: 40, rows: 44 };
    await emit(pane_checkpoint);
    await act(async () => { await new Promise((resolve) => setTimeout(resolve, 100)); });
    expect(api.resizeAttachment).toHaveBeenCalledTimes(before_pane_geometry);
  });

  it("keeps a pending automatic acquisition through an unsolicited status and still stops on real ownership loss", async () => {
    vi.spyOn(renderer, "observeDimensions").mockImplementation(() => () => {});
    const { result } = renderHook(() => useAttachment(renderer, true));
    await act(async () => { await result.current.connect(first, { resize_with_window: false }); });
    const attachment_id = result.current.state.attachment_id!;
    await act(async () => { await result.current.toggleResizeWithWindow(); });
    await emit({ event_type: "lease_status", attachment_id, lease: "layout", notification: true, status: { held: false, owned_by_client: false } });
    expect(result.current.state.resize_with_window).toBe(true);
    await emit({ event_type: "lease_status", attachment_id, lease: "layout", notification: false, status: { held: true, owned_by_client: true } });
    expect(result.current.state.resize_with_window).toBe(true);
    await emit({ event_type: "lease_status", attachment_id, lease: "layout", notification: true, status: { held: true, owned_by_client: false } });
    expect(result.current.state.resize_with_window).toBe(false);
    expect(result.current.state.resize_control_desired).toBe(true);
    expect(api.releaseAttachmentLease).not.toHaveBeenCalled();
  });

  it("follows the current viewport only after Take resize control succeeds", async () => {
    const proposal = vi.spyOn(renderer, "proposeDimensions").mockReturnValue({ columns: 100, rows: 30 });
    const { result } = renderHook(() => useAttachment(renderer, true, undefined, true));
    await act(async () => { await result.current.connect(first, { resize_with_window: false }); });
    const attachment_id = result.current.state.attachment_id!;
    vi.useFakeTimers();
    await act(async () => { await result.current.requestResizeControl(true); });
    expect(api.acquireAttachmentLease).toHaveBeenCalledExactlyOnceWith({ attachment_id, lease: "layout" });
    await act(async () => { await vi.advanceTimersByTimeAsync(100); });
    expect(api.resizeAttachment).not.toHaveBeenCalled();

    const viewport = { columns: 124, rows: 34 };
    proposal.mockReturnValue(viewport);
    await emit({ event_type: "lease_status", attachment_id, lease: "layout", status: { held: true, owned_by_client: true } });
    await act(async () => { await vi.advanceTimersByTimeAsync(100); });
    expect(result.current.state.resize_with_window).toBe(true);
    expect(api.resizeAttachment).toHaveBeenCalledExactlyOnceWith({ attachment_id, terminal_size: { ...size, ...viewport } });
  });

  it("acquires a free lease after attach without resizing a manually fixed grid", async () => {
    vi.spyOn(renderer, "proposeDimensions").mockReturnValue({ columns: 120, rows: 38 });
    const { result } = renderHook(() => useAttachment(renderer, true, undefined, false));
    await act(async () => { await result.current.connect(first, { resize_with_window: true }); });
    const attachment_id = result.current.state.attachment_id!;
    expect(api.openAttachment.mock.lastCall![0].request_layout_lease).toBe(false);
    expect(api.acquireAttachmentLease).toHaveBeenCalledExactlyOnceWith({ attachment_id, lease: "layout" });
    vi.useFakeTimers();
    await emit({ event_type: "lease_status", attachment_id, lease: "layout", status: { held: true, owned_by_client: true } });
    await act(async () => { await vi.advanceTimersByTimeAsync(100); });
    expect(result.current.state).toMatchObject({ resize_with_window: false, layout_lease: { owned_by_client: true } });
    expect(api.resizeAttachment).not.toHaveBeenCalled();
    expect(api.releaseAttachmentLease).not.toHaveBeenCalled();
  });

  it("takes manual resize control without a viewport and retains it when automatic sizing stops", async () => {
    vi.spyOn(renderer, "proposeDimensions").mockReturnValue(null);
    const { result } = renderHook(() => useAttachment(renderer, true));
    await act(async () => { await result.current.connect(first, { resize_with_window: false }); });
    const attachment_id = result.current.state.attachment_id!;
    await act(async () => { await result.current.requestResizeControl(true); });
    expect(api.acquireAttachmentLease).toHaveBeenCalledExactlyOnceWith({ attachment_id, lease: "layout" });
    await emit({ event_type: "lease_status", attachment_id, lease: "layout", status: { held: true, owned_by_client: true } });
    expect(result.current.state).toMatchObject({ resize_with_window: false, resize_control_desired: true, layout_lease: { owned_by_client: true } });
    expect(api.releaseAttachmentLease).not.toHaveBeenCalled();
    expect(api.resizeAttachment).not.toHaveBeenCalled();
    await act(async () => { await result.current.toggleResizeWithWindow({ ...size, columns: 100 }); });
    expect(api.acquireAttachmentLease).toHaveBeenCalledOnce();
    await waitFor(() => expect(api.resizeAttachment).toHaveBeenCalledWith({
      attachment_id, terminal_size: { ...size, columns: 100 },
    }));
    await act(async () => { await result.current.toggleResizeWithWindow(); });
    expect(result.current.state).toMatchObject({ resize_with_window: false, resize_control_desired: true, layout_lease: { owned_by_client: true } });
    expect(api.releaseAttachmentLease).not.toHaveBeenCalled();
    await act(async () => { await result.current.requestResizeControl(false); });
    expect(api.releaseAttachmentLease).toHaveBeenCalledExactlyOnceWith({ attachment_id, lease: "layout" });
    expect(result.current.state).toMatchObject({ resize_with_window: false, resize_control_desired: false });
  });

  it("reconnects manual control without resizing during attach and honors an explicit release", async () => {
    const { result } = renderHook(() => useAttachment(renderer, true));
    await act(async () => { await result.current.connect(first, { resize_with_window: false, resize_control: true }); });
    expect(api.openAttachment.mock.lastCall![0].request_layout_lease).toBe(false);
    expect(api.acquireAttachmentLease).toHaveBeenCalledTimes(1);
    const attachment_id = result.current.state.attachment_id!;
    await emit({ event_type: "lease_status", attachment_id, lease: "layout", status: { held: true, owned_by_client: true } });
    await act(async () => { await result.current.reconnect(); });
    expect(api.openAttachment.mock.lastCall![0].request_layout_lease).toBe(false);
    expect(api.acquireAttachmentLease).toHaveBeenCalledTimes(2);
    expect(api.resizeAttachment).not.toHaveBeenCalled();
    await act(async () => { await result.current.requestResizeControl(false); await result.current.reconnect(); });
    expect(api.acquireAttachmentLease).toHaveBeenCalledTimes(2);
    expect(result.current.state.resize_control_desired).toBe(false);
  });

  it("resumes a hidden layout owner at its last size and follows its first visible measurement", async () => {
    const open = api.openAttachment.getMockImplementation()!;
    const layout_lease = { held: true, owned_by_client: true };
    api.openAttachment.mockImplementation(async (...args) => {
      const response = await open(...args);
      response.attached.layout_lease = layout_lease;
      return response;
    });
    const initial = { columns: 108, rows: 32 };
    const proposal = vi.spyOn(renderer, "proposeDimensions").mockReturnValue(initial);
    const observe = vi.spyOn(renderer, "observeDimensions").mockImplementation(() => () => {});
    renderer.selectSession(first);
    const scoped = renderer.sessionRenderer(first);
    const { result } = renderHook(() => useAttachment(scoped, true));
    await act(async () => { await result.current.connect(first, { terminal_id: first.terminal_id }); });
    const attachment_id = result.current.state.attachment_id!;
    renderer.selectSession(second);
    expect(scoped.proposeDimensions()).toBeNull();
    vi.useFakeTimers();
    await emit({ event_type: "attachment_exited", attachment_id, reason: "connection_closed",
      exit_code: null, next_sequence: null, received_sequence: "0" });
    await act(async () => { await vi.advanceTimersByTimeAsync(250); });
    expect(api.openAttachment.mock.lastCall![0]).toMatchObject({
      resume_attachment_id: attachment_id, terminal_size: { ...size, ...initial }, request_layout_lease: false,
    });
    expect(result.current.state).toMatchObject({ phase: "attached", layout_lease, resize_with_window: true });
    expect(api.acquireAttachmentLease).not.toHaveBeenCalled();

    const viewport = { columns: 128, rows: 40 };
    proposal.mockReturnValue(viewport);
    const measure = observe.mock.lastCall![0];
    act(() => measure(viewport));
    await act(async () => { await vi.advanceTimersByTimeAsync(100); });
    expect(api.resizeAttachment).not.toHaveBeenCalled();
    renderer.selectSession(first);
    act(() => measure(viewport));
    await act(async () => { await vi.advanceTimersByTimeAsync(100); });
    expect(api.resizeAttachment).toHaveBeenCalledExactlyOnceWith({
      attachment_id: result.current.state.attachment_id, terminal_size: { ...size, ...viewport },
    });
  });

  it("resumes manual layout ownership at the observed canvas size", async () => {
    vi.spyOn(renderer, "proposeDimensions").mockReturnValue({ columns: 90, rows: 30 });
    const { result } = renderHook(() => useAttachment(renderer, true));
    await act(async () => { await result.current.connect(first, { resize_with_window: false, resize_control: true }); });
    const attachment_id = result.current.state.attachment_id!;
    const canvas_size = { ...size, columns: 160, rows: 36 };
    const layout_lease = { held: true, owned_by_client: true };
    await emit({ event_type: "view_changed", attachment_id, view: {
      session_id: first.session_id, session_name: first.name, view_id: first.view_id!, revision: "1",
      canvas_size, zoomed_terminal_id: null, panes: [], terminals: [], layout: { kind: "terminal", terminal_id: first.terminal_id! },
    } });
    await emit({ event_type: "lease_status", attachment_id, lease: "layout", status: layout_lease });
    const open = api.openAttachment.getMockImplementation()!;
    api.openAttachment.mockImplementationOnce(async (...args) => {
      const response = await open(...args);
      response.attached.layout_lease = layout_lease;
      return response;
    });
    vi.useFakeTimers();
    await emit({ event_type: "attachment_exited", attachment_id, reason: "connection_closed",
      exit_code: null, next_sequence: null, received_sequence: "0" });
    await act(async () => { await vi.advanceTimersByTimeAsync(250); });

    expect(api.openAttachment.mock.lastCall?.[0]).toMatchObject({
      resume_attachment_id: attachment_id, terminal_size: canvas_size, request_layout_lease: false,
    });
    expect(api.acquireAttachmentLease).toHaveBeenCalledOnce();
    expect(api.resizeAttachment).not.toHaveBeenCalled();
    expect(result.current.state).toMatchObject({ phase: "attached", layout_lease, resize_with_window: false });
  });

  it.each([true, false])("adopts moved view identity and preserves authoritative loss notifications (before view=%s)", async (before_view) => {
    const { result } = renderHook(() => useAttachment(renderer, true));
    await act(async () => { await result.current.connect(first, { resize_with_window: false, resize_control: true }); });
    const attachment_id = result.current.state.attachment_id!;
    await emit({ event_type: "lease_status", attachment_id, lease: "layout", status: { held: true, owned_by_client: true } });
    const lost = { event_type: "lease_status" as const, attachment_id, lease: "layout" as const, notification: true, status: { held: true, owned_by_client: false } };
    if (before_view) await emit(lost);
    await emit({ event_type: "view_changed", attachment_id, view: { session_id: "moved", session_name: "Moved", view_id: "moved-view", revision: "1",
      canvas_size: size, zoomed_terminal_id: null, panes: [], terminals: [], layout: { kind: "terminal", terminal_id: first.terminal_id! } } });
    if (!before_view) await emit(lost);
    expect(result.current.state.session).toMatchObject({ session_id: "moved", view_id: "moved-view", name: "Moved" });
    expect(result.current.state.layout_lease).toEqual({ held: true, owned_by_client: false });
    await expect(resizeSessionDivider(first, { view_id: first.view_id!, expected_revision: "1", split_path: [], boundary: 0, position: 40 })).rejects.toThrow("Take resize control");
    await emit({ event_type: "lease_status", attachment_id, lease: "layout", status: { held: false, owned_by_client: false } });
    expect(result.current.state.message ?? "").not.toContain("Another");
  });

  it.each([true, false])("preserves unchanged authoritative lease flags across a view transfer (owned=%s)", async (owned) => {
    const { result } = renderHook(() => useAttachment(renderer, true));
    await act(async () => { await result.current.connect(first, { resize_with_window: false, resize_control: true }); });
    const attachment_id = result.current.state.attachment_id!;
    const status = { held: true, owned_by_client: owned };
    await emit({ event_type: "lease_status", attachment_id, lease: "layout", status });
    if (owned) {
      await act(async () => { await result.current.toggleResizeWithWindow(); });
      // A reply already authoritatively describes the destination view, but
      // its view-watch event may reach this stream afterward.
      await emit({ event_type: "lease_status", attachment_id, lease: "layout", status });
    }
    await emit({ event_type: "view_changed", attachment_id, view: { session_id: "moved", session_name: "Moved", view_id: "moved-view", revision: "1",
      canvas_size: size, zoomed_terminal_id: null, panes: [], terminals: [], layout: { kind: "terminal", terminal_id: first.terminal_id! } } });
    expect(result.current.state.layout_lease).toEqual(status);
    expect(result.current.state.resize_with_window).toBe(owned);
    expect(api.releaseAttachmentLease).not.toHaveBeenCalled();
  });
  it("queues a lossless exact divider command and handles correlated stale-view rejection without ending the attachment", async () => {
    const { result } = renderHook(() => useAttachment(renderer));
    await act(async () => { await result.current.connect(first, { resize_with_window: true }); });
    const attachment_id = result.current.state.attachment_id!;
    await emit({ event_type: "lease_status", attachment_id, lease: "layout", status: { held: true, owned_by_client: true } });
    const divider = { view_id: first.view_id!, expected_revision: "18446744073709551615", split_path: [0, 2], boundary: 1, position: 60 };
    const resizing = resizeSessionDivider(first, divider);
    const request = api.resizeAttachmentDivider.mock.lastCall![0];
    expect(request).toEqual({ attachment_id, request_id: expect.any(String), ...divider });
    const failure = expect(resizing).rejects.toThrow("view changed; reload before dragging a divider");
    await emit({ event_type: "pane_resize_result", attachment_id, request_id: request.request_id,
      view: null, error: { code: "invalid_request", message: "view changed; reload before dragging a divider" } });
    await failure;
    expect(result.current.state.phase).toBe("attached");
    expect(result.current.state.layout_lease.owned_by_client).toBe(true);
    expect(api.resizeAttachmentPane).not.toHaveBeenCalled();
  });
  it("keeps pane resize acknowledgements correlated and nonfatal through the live attachment", async () => {
    const { result } = renderHook(() => useAttachment(renderer));
    await act(async () => { await result.current.connect(first, { resize_with_window: true }); });
    const attachment_id = result.current.state.attachment_id!;
    await expect(resizeSessionPane(first, "secondary", "right", 1)).rejects.toThrow("Take resize control");
    expect(api.resizeAttachmentPane).not.toHaveBeenCalled();
    await emit({ event_type: "lease_status", attachment_id, lease: "layout", status: { held: true, owned_by_client: true } });
    api.resizeAttachmentPane.mockResolvedValue(undefined);
    const view: SessionView = {
      session_id: first.session_id, session_name: first.name, view_id: first.view_id!, revision: "2",
      canvas_size: size, zoomed_terminal_id: null, panes: [],
      layout: { kind: "split", axis: "horizontal", weights: [2, 1], children: [{ kind: "terminal", terminal_id: first.terminal_id! }, { kind: "terminal", terminal_id: "secondary" }] }, terminals: [],
    };
    let completed = false;
    const resizing = resizeSessionPane(first, "secondary", "right", 5).then((view) => { completed = true; return view; });
    const request = api.resizeAttachmentPane.mock.lastCall![0];
    expect(request).toEqual({ attachment_id, terminal_id: "secondary", direction: "right", amount: 5, request_id: expect.any(String) });
    await emit({ event_type: "view_changed", attachment_id, view });
    expect(completed).toBe(false);
    await emit({ event_type: "pane_resize_result", attachment_id, request_id: request.request_id, view, error: null });
    expect(await resizing).toEqual(view);
    const rejected = resizeSessionPane(first, "secondary", "left", 1);
    const failure = expect(rejected).rejects.toThrow("Another client owns layout.");
    await emit({ event_type: "pane_resize_result", attachment_id, request_id: api.resizeAttachmentPane.mock.lastCall![0].request_id, view: null, error: { code: "layout_lease_required", message: "Another client owns layout." } });
    await failure;
    expect(result.current.state.layout_lease.owned_by_client).toBe(false);
    expect(result.current.state.resize_with_window).toBe(false);
    await expect(resizeSessionPane(first, "secondary", "left", 1)).rejects.toThrow("Take resize control");
    expect(api.resizeAttachmentPane).toHaveBeenCalledTimes(2);
    expect(result.current.state.phase).toBe("attached");
    expect(api.acknowledgeAttachmentEvent).not.toHaveBeenCalled();
  });
  it.each(["input", "layout"] as const)("reflects %s lease denial without ending the live attachment", async (lease) => {
    const { result } = renderHook(() => useAttachment(renderer));
    await act(async () => { await result.current.connect(first, { resize_with_window: true }); });
    const attachment_id = result.current.state.attachment_id!;
    await emit({ event_type: "lease_status", attachment_id, lease, status: { held: true, owned_by_client: true } });
    await emit({ event_type: "server_error", attachment_id, code: `${lease}_lease_required`, message: "Ownership was released." });
    expect(result.current.state[`${lease}_lease`].owned_by_client).toBe(false);
    expect(result.current.state.phase).toBe("attached");
    if (lease === "input") {
      result.current.handleInput(new Uint8Array([97]));
      expect(api.sendInput).not.toHaveBeenCalled();
    } else {
      expect(result.current.state.resize_with_window).toBe(false);
      await expect(resizeSessionPane(first, "secondary", "left", 1)).rejects.toThrow("Take resize control");
      expect(api.resizeAttachmentPane).not.toHaveBeenCalled();
    }
  });

  it("dispatches shared zoom over the owned attachment and resolves on its view event", async () => {
    const { result } = renderHook(() => useAttachment(renderer));
    await act(async () => { await result.current.connect(first, { resize_with_window: true }); });
    const attachment_id = result.current.state.attachment_id!;
    await emit({ event_type: "lease_status", attachment_id, lease: "layout", status: { held: true, owned_by_client: true } });
    api.setAttachmentViewZoom.mockResolvedValue(undefined);
    const view: SessionView = {
      session_id: first.session_id, session_name: first.name, view_id: first.view_id!, revision: "2",
      canvas_size: size, zoomed_terminal_id: first.terminal_id!,
      panes: [{ terminal_id: first.terminal_id!, left: 0, top: 0, columns: 80, rows: 24 }],
      layout: { kind: "terminal", terminal_id: first.terminal_id! }, terminals: [],
    };
    const changing = setSessionViewZoom(first, first.terminal_id!, { ...view, revision: "1", zoomed_terminal_id: null });
    expect(api.setAttachmentViewZoom).toHaveBeenCalledExactlyOnceWith({ attachment_id, terminal_id: first.terminal_id });
    await emit({ event_type: "view_changed", attachment_id, view });
    expect(await changing).toEqual(view);
    expect(result.current.state.phase).toBe("attached");
    expect(api.acknowledgeAttachmentEvent).not.toHaveBeenCalled();
  });

  it("keeps inline Codex scrollback through delayed sync and repairs a failed transfer while idle", async () => {
    api.sendInput.mockResolvedValue(undefined);
    renderer.selectSession(first);
    const pane = renderer.sessionRenderer(first);
    const { result } = renderHook(() => useAttachment(pane, true));
    await act(async () => { await result.current.connect(first, { resize_with_window: false }); });
    const attachment_id = result.current.state.attachment_id!;
    const turn = (index: number) => `\x1b[36mTurn\x1b[0m ${index}`;
    const region = size.rows - 3;
    let sequence = 0;
    async function preview(id: string, count: number, recent: number): Promise<HistoryReadyEvent> {
      const lines = Array.from({ length: count }, (_, i) => `Turn ${i}`);
      const screen = Array.from({ length: region }, (_, i) => turn(count + i)).join("\r\n") + `\x1b[${size.rows};1HAsk Codex`;
      const event = withHistoryManifest(checkpoint(attachment_id, screen, String(sequence)));
      event.event_id = id;
      event.history.lines = lines.slice(count - recent);
      event.history.retained_bytes = String(lines.join("\n").length);
      event.history_manifest = {
        ...event.history_manifest!, snapshot_id: id, total_rows: String(count), total_lines: String(count),
        total_bytes: event.history.retained_bytes, first_line: String(count - recent), content_hash: `fixture-${count}`,
      };
      await emit(event);
      expect(result.current.state.history_loading).toBe(true);
      return {
        ...syncedHistory(event), snapshot_id: id,
        rows: lines.map((text) => ({ text, wrapped: false, styles: [
          { start: 0, length: 4, style: { foreground: { kind: "indexed", index: 6 } } },
        ] })),
      };
    }
    function expectHistory(count: number, anchor: number) {
      const buffer = visibleTerminal().terminal.buffer.active;
      expect(buffer.type).toBe("normal");
      expect(buffer.baseY).toBe(count);
      expect(buffer.viewportY).toBe(anchor);
      expect(buffer.getLine(anchor)?.getCell(0)?.getFgColor()).toBe(6);
      expect(Array.from({ length: count + region }, (_, i) => buffer.getLine(i)?.translateToString(true)))
        .toEqual(Array.from({ length: count + region }, (_, i) => `Turn ${i}`));
      expect(buffer.getLine(count + size.rows - 1)?.translateToString(true)).toBe("Ask Codex");
    }
    async function finish(synced: HistoryReadyEvent) {
      await emit(synced);
      await waitFor(() => expect(result.current.state)
        .toMatchObject({ phase: "attached", history_loading: false, history_gap: false }));
    }
    await finish(await preview("initial", 180, 12));
    visibleTerminal().terminal.scrollToLine(4);
    expectHistory(180, 4);
    const incremental = await preview("incremental", 180, 0);
    expectHistory(180, 4);
    renderer.scrollOutput("ArrowUp");
    await act(async () => result.current.handleInput(new TextEncoder().encode("continue")));
    expect(api.sendInput).toHaveBeenCalledExactlyOnceWith({ attachment_id, data_base64: btoa("continue") });
    // Codex inserts finalized messages above the fixed input area.
    const insert = `\x1b[1;${region}r\x1b[${region};1H` +
      [180, 181, 182].map((i) => "\r\n" + turn(i + region)).join("") + `\x1b[r\x1b[${size.rows};1H`;
    await emit(output(attachment_id, sequence, insert));
    sequence += insert.length;
    expectHistory(183, 3);
    await finish(incremental);
    expectHistory(183, 3);

    // Fail staging, then deliver a fresh checkpoint only if the idle client asks.
    const broken = await preview("short", 183, 3);
    expectHistory(183, 3);
    broken.rows[0].text = "\x1b[3J";
    await emit(broken);
    await waitFor(() => expect(api.requestAttachmentCheckpoint).toHaveBeenCalledExactlyOnceWith({ attachment_id }));
    expectHistory(183, 3);
    await finish(await preview("retry", 183, 0));
    expectHistory(183, 3);
    expect(api.resizeAttachment).not.toHaveBeenCalled();
    expect(api.openAttachment).toHaveBeenCalledOnce();
  });

  it.each([false, true])("loads a recent preview quietly and clears raw replay gaps after hydration (raw gap=%s)", async (source_gap) => {
    let finish!: (applied: boolean) => void;
    vi.spyOn(renderer, "syncHistory").mockImplementation(() => new Promise((resolve) => { finish = resolve; }));
    const { result } = renderHook(() => useAttachment(renderer));
    await act(async () => { await result.current.connect(first); });
    const initial = withHistoryManifest(checkpoint(result.current.state.attachment_id!, "live"));
    initial.history_manifest!.first_line = "1";
    initial.history_gap = source_gap;
    await emit(initial);
    expect(result.current.state).toMatchObject({ history_loading: true, history_gap: false });
    await emit(syncedHistory(initial));
    await act(async () => { finish(true); });
    expect(result.current.state).toMatchObject({ history_loading: false, history_gap: false });
    expect(api.requestAttachmentCheckpoint).not.toHaveBeenCalled();
  });

  it.each(["seed only", "manifest"])("classifies truncation from %s in an idle shell", async (source) => {
    let finish!: (applied: boolean) => void;
    vi.spyOn(renderer, "syncHistory").mockImplementation(() => new Promise((resolve) => { finish = resolve; }));
    const { result } = renderHook(() => useAttachment(renderer));
    await act(async () => { await result.current.connect(first); });
    const initial = withHistoryManifest(checkpoint(result.current.state.attachment_id!, "live"));
    initial.history_gap = true;
    initial.history.truncated = source === "seed only";
    initial.history_manifest!.truncated = source === "manifest";
    await emit(initial);
    expect(result.current.state).toMatchObject({ history_loading: true, history_gap: false });
    const completed = syncedHistory(initial);
    await emit(completed);
    await act(async () => { finish(true); });
    expect(result.current.state).toMatchObject({ history_loading: false, history_gap: false, history_limited: source !== "seed only" });
    expect(api.requestAttachmentCheckpoint).not.toHaveBeenCalled();
  });

  it.each([false, true].flatMap((raw_gap) => [false, true].map((truncated) => ({ raw_gap, truncated }))))(
    "finishes inline legacy history without treating raw replay gap as loss ($raw_gap, $truncated)", async ({ raw_gap, truncated }) => {
      const { result } = renderHook(() => useAttachment(renderer));
      await act(async () => { await result.current.connect(first); });
      const initial = checkpoint(result.current.state.attachment_id!, "legacy live");
      initial.history_gap = raw_gap;
      initial.history.truncated = truncated;
      initial.history.lines = ["retained legacy history"];
      await emit(initial);
      expect(result.current.state).toMatchObject({ history_loading: false, history_gap: false, history_limited: truncated });
      expect(visibleTerminal().terminal.buffer.normal.getLine(0)?.translateToString(true)).toBe("retained legacy history");
    },
  );

  it.each([false, true])("keeps legacy background history quiet until its stage completes (truncated=%s)", async (truncated) => {
    let finish!: (applied: boolean) => void;
    vi.spyOn(renderer, "pendingHistory").mockReturnValue(new Promise((resolve) => { finish = resolve; }));
    const store = new NotificationStore();
    const { result } = renderHook(() => {
      const attachment = useAttachment(renderer);
      useAttachmentNotifications(attachment);
      return attachment;
    }, { wrapper: ({ children }: { children: ReactNode }) => <NotificationProvider store={store}>{children}</NotificationProvider> });
    await act(async () => { await result.current.connect(first); });
    const initial = checkpoint(result.current.state.attachment_id!, "legacy live");
    initial.history.truncated = truncated;
    initial.history.lines = ["legacy history"];
    await emit(initial);
    expect(result.current.state).toMatchObject({ history_loading: true, history_gap: false });
    expect(store.snapshot().entries.filter((entry) => entry.source_key.startsWith("history:"))).toHaveLength(0);
    await act(async () => { finish(true); });
    expect(result.current.state).toMatchObject({ history_loading: false, history_gap: false, history_limited: truncated });
    expect(store.snapshot().entries.filter((entry) => entry.source_key.startsWith("history:"))).toHaveLength(0);
  });

  it("ignores a stale legacy stage completion after a new checkpoint recovers history", async () => {
    let finish!: (applied: boolean) => void;
    vi.spyOn(renderer, "pendingHistory").mockReturnValueOnce(new Promise((resolve) => { finish = resolve; })).mockReturnValue(null);
    const { result } = renderHook(() => useAttachment(renderer));
    await act(async () => { await result.current.connect(first); });
    const initial = checkpoint(result.current.state.attachment_id!, "legacy live");
    initial.history.truncated = true;
    await emit(initial);
    expect(result.current.state).toMatchObject({ history_loading: true, history_gap: false });
    await emit(checkpoint(initial.attachment_id, "replacement", "1"));
    expect(result.current.state).toMatchObject({ history_loading: false, history_gap: false, history_limited: false });
    await act(async () => { finish(false); });
    expect(result.current.state).toMatchObject({ history_loading: false, history_gap: false });
  });

  it("does not publish a response raw gap while its fresh checkpoint is pending", async () => {
    const original_open = api.openAttachment.getMockImplementation()!;
    api.openAttachment.mockImplementationOnce(async (...args) => {
      const response = await original_open(...args);
      return { ...response, attached: { ...response.attached, history_gap: true } };
    });
    const { result } = renderHook(() => useAttachment(renderer));
    await act(async () => { await result.current.connect(first); });
    expect(result.current.state).toMatchObject({ phase: "attached", history_loading: true, history_gap: false });
    const initial = checkpoint(result.current.state.attachment_id!, "authoritative");
    initial.history_gap = true;
    await emit(initial);
    expect(result.current.state).toMatchObject({ history_loading: false, history_gap: false });
  });

  it("requests a fresh checkpoint when current history cannot catch up", async () => {
    vi.spyOn(renderer, "syncHistory").mockResolvedValue(false);
    const { result } = renderHook(() => useAttachment(renderer));
    await act(async () => { await result.current.connect(first); });
    const initial = withHistoryManifest(checkpoint(result.current.state.attachment_id!, "live"));
    await emit(initial);
    await emit(syncedHistory(initial));
    expect(api.requestAttachmentCheckpoint).toHaveBeenCalledExactlyOnceWith({ attachment_id: initial.attachment_id });
    expect(result.current.state).toMatchObject({ history_loading: true, history_gap: false });
    expect(result.current.state.phase).toBe("attached");
  });

  it("stops waiting when the process exits after submitting a replacement checkpoint request", async () => {
    vi.spyOn(renderer, "syncHistory").mockResolvedValue(false);
    const { result } = renderHook(() => useAttachment(renderer));
    await act(async () => { await result.current.connect(first); });
    const initial = withHistoryManifest(checkpoint(result.current.state.attachment_id!, "final screen"));
    await emit(initial);
    await emit(syncedHistory(initial));
    expect(api.requestAttachmentCheckpoint).toHaveBeenCalledExactlyOnceWith({ attachment_id: initial.attachment_id });
    expect(result.current.state).toMatchObject({ history_loading: true, history_gap: false });
    await emit({ event_type: "session_ended", attachment_id: initial.attachment_id, session_id: first.session_id, exit_code: 0 });
    await emit({ event_type: "attachment_exited", attachment_id: initial.attachment_id, reason: "session_ended",
      next_sequence: "0", received_sequence: "0", exit_code: 0 });
    expect(result.current.state).toMatchObject({ phase: "ended", history_loading: false, history_gap: true });
    expect(api.requestAttachmentCheckpoint).toHaveBeenCalledOnce();
  });

  it.each(["legacy", "manifest"])("repairs interrupted %s history after a geometry change when supported", async (kind) => {
    let finish!: (applied: boolean) => void;
    if (kind === "legacy") vi.spyOn(renderer, "pendingHistory").mockReturnValue(new Promise((resolve) => { finish = resolve; }));
    else vi.spyOn(renderer, "syncHistory").mockResolvedValue(true);
    const { result } = renderHook(() => useAttachment(renderer));
    await act(async () => { await result.current.connect(first); });
    const initial = checkpoint(result.current.state.attachment_id!, "live", "10");
    await emit(kind === "manifest" ? withHistoryManifest(initial) : initial);
    expect(result.current.state).toMatchObject({ history_loading: true, history_gap: false });
    await emit({ event_type: "pty_geometry_changed", attachment_id: initial.attachment_id, event_id: "geometry",
      terminal_size: { ...size, columns: 100 }, observed_sequence: "10" });
    if (kind === "legacy") {
      await act(async () => { finish(true); });
      expect(api.requestAttachmentCheckpoint).not.toHaveBeenCalled();
      expect(result.current.state).toMatchObject({ history_loading: false, history_gap: true });
    } else {
      await emit(syncedHistory(initial));
      expect(api.requestAttachmentCheckpoint).toHaveBeenCalledExactlyOnceWith({ attachment_id: initial.attachment_id });
      expect(renderer.syncHistory).not.toHaveBeenCalled();
      expect(result.current.state).toMatchObject({ history_loading: true, history_gap: false });
    }
  });

  it("does not claim a history gap when geometry changes after history is complete", async () => {
    const { result } = renderHook(() => useAttachment(renderer));
    await act(async () => { await result.current.connect(first); });
    const initial = checkpoint(result.current.state.attachment_id!, "complete", "10");
    await emit(initial);
    expect(result.current.state).toMatchObject({ history_loading: false, history_gap: false });
    await emit({ event_type: "pty_geometry_changed", attachment_id: initial.attachment_id, event_id: "geometry",
      terminal_size: { ...size, columns: 100 }, observed_sequence: "10" });
    expect(result.current.state).toMatchObject({ history_loading: false, history_gap: false });
  });

  // With the renderer mocked there is no xterm tick to wait for. Avoid
  // testing-library's real-time waitFor inside the recovery test clock.
  async function emitMockCheckpoint(event: ReplaceEvent) {
    await act(async () => channels.get(event.attachment_id)!(event));
    expect(api.acknowledgeAttachmentEvent).toHaveBeenLastCalledWith({
      attachment_id: event.attachment_id, event_id: event.event_id,
    });
  }

  it("recovers an idle pane after a rejected stage and a failed request without waiting for output or resize", async () => {
    vi.spyOn(renderer, "restoreCheckpoint").mockResolvedValue(undefined);
    vi.spyOn(renderer, "syncHistory").mockRejectedValueOnce(new Error("Rejected stage")).mockResolvedValue(true);
    api.requestAttachmentCheckpoint.mockRejectedValueOnce(new Error("Failed to request replacement"));
    const { result } = renderHook(() => useAttachment(renderer));
    await act(async () => { await result.current.connect(first); });
    const initial = withHistoryManifest(checkpoint(result.current.state.attachment_id!, "live"));
    vi.useFakeTimers();
    await emitMockCheckpoint(initial);
    await emit(syncedHistory(initial));
    expect(api.requestAttachmentCheckpoint).toHaveBeenCalledOnce();
    expect(result.current.state).toMatchObject({ history_loading: true, history_gap: false });
    await act(async () => { await vi.advanceTimersByTimeAsync(999); });
    expect(api.requestAttachmentCheckpoint).toHaveBeenCalledOnce();
    await act(async () => { await vi.advanceTimersByTimeAsync(1); });
    expect(api.requestAttachmentCheckpoint).toHaveBeenCalledTimes(2);
    await emitMockCheckpoint(initial);
    await emit(syncedHistory(initial));
    await act(async () => { await vi.advanceTimersByTimeAsync(120_000); });
    expect(api.requestAttachmentCheckpoint).toHaveBeenCalledTimes(2);
    expect(api.resizeAttachment).not.toHaveBeenCalled();
    expect(result.current.state).toMatchObject({ phase: "attached", history_loading: false, history_gap: false });
  });

  it.each(["transfer", "renderer"])("repairs a stalled %s and accepts a late success", async (stall) => {
    vi.spyOn(renderer, "restoreCheckpoint").mockResolvedValue(undefined);
    let finish!: (applied: boolean) => void;
    vi.spyOn(renderer, "syncHistory").mockImplementation(() => new Promise((resolve) => { finish = resolve; }));
    const { result } = renderHook(() => useAttachment(renderer));
    await act(async () => { await result.current.connect(first); });
    const initial = withHistoryManifest(checkpoint(result.current.state.attachment_id!, "live"));
    vi.useFakeTimers();
    await emitMockCheckpoint(initial);
    await act(async () => { await vi.advanceTimersByTimeAsync(20_000); });
    if (stall === "renderer") await emit(syncedHistory(initial));
    await act(async () => { await vi.advanceTimersByTimeAsync(stall === "renderer" ? 20_000 : 5_000); });
    expect(api.requestAttachmentCheckpoint).not.toHaveBeenCalled();
    await act(async () => { await vi.advanceTimersByTimeAsync(15_000); });
    expect(api.requestAttachmentCheckpoint).toHaveBeenCalledOnce();
    if (stall === "transfer") await emit(syncedHistory(initial));
    await act(async () => { finish(true); });
    await act(async () => { await vi.advanceTimersByTimeAsync(120_000); });
    expect(api.requestAttachmentCheckpoint).toHaveBeenCalledOnce();
    expect(result.current.state).toMatchObject({ history_loading: false, history_gap: false });
  });

  it("retries a missing checkpoint response and ignores the previous request's late failure", async () => {
    vi.spyOn(renderer, "restoreCheckpoint").mockResolvedValue(undefined);
    vi.spyOn(renderer, "syncHistory").mockImplementation(() => { throw new Error("Cannot start the renderer"); });
    let reject!: (error: Error) => void;
    api.requestAttachmentCheckpoint.mockImplementationOnce(() => new Promise((_, fail) => { reject = fail; }));
    const { result } = renderHook(() => useAttachment(renderer));
    await act(async () => { await result.current.connect(first); });
    const initial = withHistoryManifest(checkpoint(result.current.state.attachment_id!, "live"));
    vi.useFakeTimers();
    await emitMockCheckpoint(initial);
    await emit(syncedHistory(initial));
    expect(result.current.state.phase).toBe("attached");
    expect(api.requestAttachmentCheckpoint).toHaveBeenCalledOnce();
    await act(async () => { await vi.advanceTimersByTimeAsync(31_000); });
    expect(api.requestAttachmentCheckpoint).toHaveBeenCalledTimes(2);
    await act(async () => { reject(new Error("Lost first request")); });
    await act(async () => { await vi.advanceTimersByTimeAsync(6_000); });
    expect(api.requestAttachmentCheckpoint).toHaveBeenCalledTimes(2);
  });

  it("bounds repairs across failed replacement checkpoints and never resumes an incomplete preview", async () => {
    vi.spyOn(renderer, "syncHistory").mockResolvedValue(false);
    const { result } = renderHook(() => useAttachment(renderer));
    await act(async () => { await result.current.connect(first); });
    const initial = withHistoryManifest(checkpoint(result.current.state.attachment_id!, "live", "10"));
    initial.history_manifest!.truncated = true;
    await emit(initial);
    expect(renderer.resumeSequence()).toBe("10");
    vi.useFakeTimers({ shouldClearNativeTimers: true });
    vi.spyOn(renderer, "restoreCheckpoint").mockResolvedValue(undefined);
    for (const delay of [0, 1_000, 5_000]) {
      await emit(syncedHistory(initial));
      await act(async () => { await vi.advanceTimersByTimeAsync(delay); });
      await emitMockCheckpoint(initial);
    }
    await emit(syncedHistory(initial));
    await act(async () => { await vi.advanceTimersByTimeAsync(120_000); });
    expect(api.requestAttachmentCheckpoint).toHaveBeenCalledTimes(3);
    expect(result.current.state).toMatchObject({ phase: "attached", history_loading: false, history_gap: true, history_limited: false });
    await emit({ event_type: "attachment_exited", attachment_id: initial.attachment_id, reason: "connection_closed",
      exit_code: null, next_sequence: "10", received_sequence: "10" });
    await act(async () => { await vi.advanceTimersByTimeAsync(250); });
    expect(api.openAttachment).toHaveBeenCalledTimes(2);
    expect(api.openAttachment.mock.lastCall![0].resume_from).toBeNull();
  });

  it.each(["detach", "new checkpoint", "exit"])("retires a scheduled repair on %s", async (transition) => {
    vi.spyOn(renderer, "restoreCheckpoint").mockResolvedValue(undefined);
    vi.spyOn(renderer, "syncHistory").mockResolvedValue(false);
    api.requestAttachmentCheckpoint.mockRejectedValueOnce(new Error("Failed to request replacement"));
    const { result } = renderHook(() => useAttachment(renderer));
    await act(async () => { await result.current.connect(first); });
    const initial = withHistoryManifest(checkpoint(result.current.state.attachment_id!, "live"));
    vi.useFakeTimers();
    await emitMockCheckpoint(initial);
    await emit(syncedHistory(initial));
    expect(api.requestAttachmentCheckpoint).toHaveBeenCalledOnce();
    if (transition === "detach") await act(async () => result.current.detach());
    else if (transition === "new checkpoint") await emitMockCheckpoint(checkpoint(initial.attachment_id, "new", "1"));
    else await emit({ event_type: "session_ended", attachment_id: initial.attachment_id, session_id: first.session_id, exit_code: 0 });
    await act(async () => { await vi.advanceTimersByTimeAsync(120_000); });
    expect(api.requestAttachmentCheckpoint).toHaveBeenCalledOnce();
  });

  it("ignores a rejected history stage after a replacing checkpoint recovers the view", async () => {
    let fail!: (error: Error) => void;
    vi.spyOn(renderer, "syncHistory").mockImplementation(() => new Promise((_resolve, reject) => { fail = reject; }));
    const { result } = renderHook(() => useAttachment(renderer));
    await act(async () => { await result.current.connect(first); });
    const initial = withHistoryManifest(checkpoint(result.current.state.attachment_id!, "old"));
    await emit(initial);
    await emit(syncedHistory(initial));
    await emit(checkpoint(initial.attachment_id, "recovered", "1"));
    await act(async () => { fail(new Error("Obsolete stage failure")); });
    expect(result.current.state).toMatchObject({ history_loading: false, history_gap: false });
  });

  it("ignores an old history failure after a replacement checkpoint", async () => {
    let finish!: (applied: boolean) => void;
    vi.spyOn(renderer, "syncHistory").mockImplementation(() => new Promise((resolve) => { finish = resolve; }));
    const { result } = renderHook(() => useAttachment(renderer));
    await act(async () => { await result.current.connect(first); });
    const initial = withHistoryManifest(checkpoint(result.current.state.attachment_id!, "live"));
    await emit(initial);
    await emit(syncedHistory(initial));
    const replacement = withHistoryManifest(checkpoint(initial.attachment_id, "replacement"));
    replacement.history_manifest!.snapshot_id = "replacement";
    await emit(replacement);
    await act(async () => { finish(false); });
    expect(api.requestAttachmentCheckpoint).not.toHaveBeenCalled();
    expect(result.current.state.history_gap).toBe(false);
    expect(result.current.state.history_loading).toBe(true);
  });

  it("completes pending hydration after a confirmed normal exit", async () => {
    let finish!: (applied: boolean) => void;
    vi.spyOn(renderer, "syncHistory").mockImplementation(() => new Promise((resolve) => { finish = resolve; }));
    const { result } = renderHook(() => useAttachment(renderer));
    await act(async () => { await result.current.connect(first); });
    const initial = withHistoryManifest(checkpoint(result.current.state.attachment_id!, "final screen"));
    initial.history_manifest!.first_line = "1";
    initial.history_gap = true;
    await emit(initial);
    await emit(syncedHistory(initial));
    await emit({ event_type: "session_ended", attachment_id: initial.attachment_id, session_id: first.session_id, exit_code: 0 });
    await emit({ event_type: "attachment_exited", attachment_id: initial.attachment_id, reason: "session_ended", next_sequence: "0", received_sequence: "0", exit_code: 0 });
    expect(result.current.state).toMatchObject({ phase: "ended", history_loading: true, history_gap: false });
    await act(async () => { finish(true); });
    expect(result.current.state).toMatchObject({ phase: "ended", history_loading: false, history_gap: false });
  });

  it("ends history loading when the process exits before the remote transfer arrives", async () => {
    const { result } = renderHook(() => useAttachment(renderer));
    await act(async () => { await result.current.connect(first); });
    const initial = withHistoryManifest(checkpoint(result.current.state.attachment_id!, "final screen"));
    initial.history_manifest!.first_line = "1";
    await emit(initial);
    expect(result.current.state).toMatchObject({ history_loading: true, history_gap: false });
    await emit({ event_type: "session_ended", attachment_id: initial.attachment_id, session_id: first.session_id, exit_code: 0 });
    await emit({ event_type: "attachment_exited", attachment_id: initial.attachment_id, reason: "session_ended", next_sequence: "0", received_sequence: "0", exit_code: 0 });
    expect(result.current.state).toMatchObject({ phase: "ended", history_loading: false, history_gap: true });
    expect(api.requestAttachmentCheckpoint).not.toHaveBeenCalled();
  });

  it.each(["unapplied", "rejected"].flatMap((outcome) => [false, true].map((attachment_exited) => ({ outcome, attachment_exited }))))(
    "finishes failed local hydration after process exit ($outcome, transport exited=$attachment_exited)", async ({ outcome, attachment_exited }) => {
      let finish!: (applied: boolean) => void;
      let fail!: (error: Error) => void;
      vi.spyOn(renderer, "syncHistory").mockImplementation(() => new Promise((resolve, reject) => { finish = resolve; fail = reject; }));
      const { result } = renderHook(() => useAttachment(renderer));
      await act(async () => { await result.current.connect(first); });
      const initial = withHistoryManifest(checkpoint(result.current.state.attachment_id!, "final screen"));
      initial.history_manifest!.first_line = "1";
      await emit(initial);
      await emit(syncedHistory(initial));
      await emit({ event_type: "session_ended", attachment_id: initial.attachment_id, session_id: first.session_id, exit_code: 0 });
      if (attachment_exited) await emit({ event_type: "attachment_exited", attachment_id: initial.attachment_id,
        reason: "session_ended", next_sequence: "0", received_sequence: "0", exit_code: 0 });
      expect(result.current.state).toMatchObject({ phase: "ended", history_loading: true });
      await act(async () => { if (outcome === "unapplied") finish(false); else fail(new Error("History stage rejected")); });
      expect(result.current.state).toMatchObject({ phase: "ended", history_loading: false, history_gap: true });
      expect(api.requestAttachmentCheckpoint).not.toHaveBeenCalled();
    },
  );

  it("finishes received history after a normal process exit", async () => {
    const { result } = renderHook(() => useAttachment(renderer));
    await act(async () => { await result.current.connect(first); });
    const initial = withHistoryManifest(checkpoint(result.current.state.attachment_id!, "final screen"));
    initial.history_manifest!.first_line = "1";
    await emit(initial);
    await emit(syncedHistory(initial));
    await emit({ event_type: "session_ended", attachment_id: initial.attachment_id, session_id: first.session_id, exit_code: 0 });
    await emit({ event_type: "attachment_exited", attachment_id: initial.attachment_id, reason: "session_ended", next_sequence: "0", received_sequence: "0", exit_code: 0 });
    await waitFor(() => expect(visibleTerminal().terminal.buffer.normal.getLine(0)?.translateToString(true)).toBe("older history"));
    expect(result.current.state.phase).toBe("ended");
    await waitFor(() => expect(result.current.state.history_gap).toBe(false));
    expect(result.current.state.history_loading).toBe(false);
    expect(api.requestAttachmentCheckpoint).not.toHaveBeenCalled();
  });

  it("keeps applying and acknowledging live output while older history is staged", async () => {
    const { result } = renderHook(() => useAttachment(renderer));
    await act(async () => { await result.current.connect(first, { terminal_id: first.terminal_id }); });
    const initial = withHistoryManifest(checkpoint(result.current.state.attachment_id!, "live"));
    await emit(initial);
    await emit({ event_type: "advance", kind: "raw", attachment_id: initial.attachment_id, event_id: "live-6", sequence_start: "0", sequence_end: "6", data_base64: btoa(" newer") });
    const acknowledgements = api.acknowledgeAttachmentEvent.mock.calls.length;
    await emit(syncedHistory(initial));
    await emit({ event_type: "advance", kind: "raw", attachment_id: initial.attachment_id, event_id: "live-7", sequence_start: "6", sequence_end: "7", data_base64: btoa("!") });
    expect(result.current.state.has_applied_content).toBe(true);
    expect(renderer.resumeSequence()).toBe("7");
    expect(api.acknowledgeAttachmentEvent).toHaveBeenCalledTimes(acknowledgements + 1);
    await waitFor(() => expect(result.current.state.history_loading).toBe(false));
    const terminal = visibleTerminal().terminal;
    expect(line(terminal)).toBe("older history");
    expect(line(terminal, terminal.buffer.active.baseY)).toBe("live newer!");
    expect(renderer.resumeSequence()).toBe("7");
  });

  it("does not put a pending history transfer on the acknowledgement tail and cancels it on detach", async () => {
    let finish!: (applied: boolean) => void;
    const syncing = vi.spyOn(renderer, "syncHistory").mockReturnValue(new Promise<boolean>((resolve) => { finish = resolve; }));
    const cancel = vi.spyOn(renderer, "cancelHistory");
    const { result } = renderHook(() => useAttachment(renderer));
    await act(async () => { await result.current.connect(first, { terminal_id: first.terminal_id }); });
    const initial = withHistoryManifest(checkpoint(result.current.state.attachment_id!, "live"));
    await emit(initial);
    await emit(syncedHistory(initial));
    expect(syncing).toHaveBeenCalledOnce();
    await emit({ event_type: "advance", kind: "raw", attachment_id: initial.attachment_id, event_id: "live-1", sequence_start: "0", sequence_end: "1", data_base64: btoa("!") });
    expect(renderer.resumeSequence()).toBe("1");
    expect(api.acknowledgeAttachmentEvent).toHaveBeenLastCalledWith({ attachment_id: initial.attachment_id, event_id: "live-1" });
    cancel.mockClear();
    await act(async () => { await result.current.detach(); });
    expect(cancel).toHaveBeenCalledOnce();
    await act(async () => { finish(true); });
    expect(result.current.state.phase).toBe("idle");
  });
});

describe("explicit SSH reconnect preparation", () => {
  const remote: SessionSummary = {
    ...first,
    target: { kind: "ssh", host_id: "fixture", method_id: "runtime", destination: "runtime-route" },
  };
  const authentication_required = { code: "ssh_authentication_required", message: "Authentication required" };

  function setup(request: ManualReconnectRequest) {
    return renderHook(() => useAttachment(renderer), {
      wrapper: ({ children }: { children: ReactNode }) =>
        <ManualReconnectProvider request={request}>{children}</ManualReconnectProvider>,
    });
  }

  beforeEach(() => {
    const open = api.openAttachment.getMockImplementation()!;
    api.openAttachment.mockImplementation(async (request: OpenAttachmentRequest, ...args: unknown[]) => {
      const response = await open(request, ...args);
      return { ...response, attached: { ...response.attached, session: { ...response.attached.session, target: request.target } } };
    });
  });

  it("preserves focus moved to another control while authentication is pending", async () => {
    let authenticate!: (connected: boolean) => void;
    const prepare = vi.fn<ManualReconnectRequest>(() => new Promise((resolve) => { authenticate = resolve; }));
    const { result } = setup(prepare);
    await act(async () => { await result.current.connect(remote); });
    await emit(checkpoint(result.current.state.attachment_id!, "cached screen"));
    let reconnecting!: Promise<void>;
    await act(async () => { reconnecting = result.current.reconnect(); });
    const control = document.createElement("input");
    document.body.append(control);
    control.focus();
    await act(async () => { authenticate(true); await reconnecting; });
    expect(result.current.state.phase).toBe("attached");
    expect(document.activeElement).toBe(control);
    control.remove();
  });

  it("coalesces clicks and preserves the exact pane, screen and cursor through host preparation", async () => {
    let finish!: (connected: boolean) => void;
    const prepare = vi.fn<ManualReconnectRequest>(() => new Promise((resolve) => { finish = resolve; }));
    const { result } = setup(prepare);
    await act(async () => { await result.current.connect(remote, { terminal_id: remote.terminal_id }); });
    await emit(checkpoint(result.current.state.attachment_id!, "retained screen", "15"));
    const visible = visibleTerminal();
    vi.useFakeTimers();
    const attachment_id = result.current.state.attachment_id!;
    await act(async () => channels.get(attachment_id)!({
      event_type: "attachment_exited", attachment_id, reason: "connection_closed",
      exit_code: null, next_sequence: "15", received_sequence: "15",
    }));
    let reconnecting!: Promise<void>;
    await act(async () => {
      reconnecting = result.current.reconnect();
      expect(result.current.reconnect()).toBe(reconnecting);
    });
    expect(prepare).toHaveBeenCalledExactlyOnceWith(remote.target, expect.any(AbortSignal));
    expect(api.openAttachment).toHaveBeenCalledOnce();
    expect(api.detachAttachment).not.toHaveBeenCalled();
    await act(async () => { await vi.advanceTimersByTimeAsync(1000); });
    expect(api.openAttachment).toHaveBeenCalledOnce();
    await act(async () => { finish(true); await reconnecting; });
    expect(api.openAttachment.mock.lastCall?.[0]).toMatchObject({
      target: remote.target, session: remote.terminal_id, resume_from: "15",
      resume_attachment_id: attachment_id, request_layout_lease: false,
    });
    expect(visibleTerminal()).toBe(visible);
    expect(line(visible.terminal)).toBe("retained screen");
    expect(result.current.state.phase).toBe("attached");
  });

  it("retains the failed session and cursor when host authentication is cancelled", async () => {
    const prepare = vi.fn<ManualReconnectRequest>().mockResolvedValue(false);
    const { result } = setup(prepare);
    api.openAttachment.mockRejectedValueOnce(authentication_required);
    await act(async () => { await result.current.connect(remote, { terminal_id: remote.terminal_id }); });
    const before = result.current.state;
    await act(async () => { await result.current.reconnect(); });
    expect(result.current.state).toMatchObject({
      phase: "error", error_code: "attachment_cancelled", session: before.session,
      reconnect_sequence: before.reconnect_sequence,
    });
    expect(api.openAttachment).toHaveBeenCalledOnce();
  });

  it("does not restart automatic recovery after the user cancels host preparation", async () => {
    const prepare = vi.fn<ManualReconnectRequest>().mockResolvedValue(false);
    const { result } = setup(prepare);
    vi.useFakeTimers();
    api.openAttachment.mockRejectedValueOnce({ code: "remote_connection_timeout", message: "Service timed out" });
    await act(async () => { await result.current.connect(remote, { terminal_id: remote.terminal_id }); });
    expect(result.current.state.phase).toBe("retry_wait");
    await act(async () => { await result.current.reconnect(); });
    expect(result.current.state).toMatchObject({ phase: "error", error_code: "attachment_cancelled", session: remote });
    await act(async () => { await vi.advanceTimersByTimeAsync(5000); });
    expect(api.openAttachment).toHaveBeenCalledOnce();
    expect(prepare).toHaveBeenCalledOnce();
  });

  it.each(["new connection", "detach", "cancel", "restart", "unmount"])(
    "aborts preparation on %s and rejects its late success", async (operation) => {
      let finish!: (connected: boolean) => void;
      const prepare = vi.fn<ManualReconnectRequest>(() => new Promise((resolve) => { finish = resolve; }));
      const { result, unmount } = setup(prepare);
      api.openAttachment.mockRejectedValueOnce(authentication_required);
      await act(async () => { await result.current.connect(remote, { terminal_id: remote.terminal_id }); });
      let reconnecting!: Promise<void>;
      await act(async () => { reconnecting = result.current.reconnect(); });
      const signal = prepare.mock.calls[0][1];
      await act(async () => {
        if (operation === "new connection") await result.current.connect(second);
        else if (operation === "detach") await result.current.detach();
        else if (operation === "cancel") result.current.cancelPendingConnection(remote);
        else if (operation === "restart") result.current.resetAfterDaemonRestart();
        else unmount();
      });
      expect(signal.aborted).toBe(true);
      await act(async () => { finish(true); await reconnecting; });
      expect(api.openAttachment).toHaveBeenCalledTimes(operation === "new connection" ? 2 : 1);
      if (operation === "new connection") expect(result.current.state.session).toEqual({ ...second, terminal_size_known: true });
    },
  );

  it.each(["ssh_authentication_required", "ssh_host_disconnected"])(
    "retries host preparation once when the checked master changes (%s)", async (code) => {
      const prepare = vi.fn<ManualReconnectRequest>().mockResolvedValue(true);
      const { result } = setup(prepare);
      api.openAttachment.mockRejectedValueOnce(authentication_required);
      await act(async () => { await result.current.connect(remote, { terminal_id: remote.terminal_id }); });
      api.openAttachment.mockRejectedValueOnce({ code, message: "Master changed after status check" });
      await act(async () => { await result.current.reconnect(); });
      expect(prepare.mock.calls.map(([, , force]) => force)).toEqual([undefined, true]);
      expect(api.openAttachment).toHaveBeenCalledTimes(3);
      expect(result.current.state.phase).toBe("attached");
      expect(result.current.state.session?.target).toEqual(remote.target);
    },
  );

  it("stops after one forced host retry if authentication still cannot be used", async () => {
    const prepare = vi.fn<ManualReconnectRequest>().mockResolvedValue(true);
    const { result } = setup(prepare);
    api.openAttachment.mockRejectedValue(authentication_required);
    await act(async () => { await result.current.connect(remote, { terminal_id: remote.terminal_id }); });
    await act(async () => { await result.current.reconnect(); });
    expect(prepare.mock.calls.map(([, , force]) => force)).toEqual([undefined, true]);
    expect(api.openAttachment).toHaveBeenCalledTimes(3);
    expect(result.current.state).toMatchObject({ phase: "error", error_code: authentication_required.code });
  });

  it("does not authenticate for an old native failure after a different session is selected", async () => {
    const prepare = vi.fn<ManualReconnectRequest>().mockResolvedValue(true);
    const { result } = setup(prepare);
    api.openAttachment.mockRejectedValueOnce(authentication_required);
    await act(async () => { await result.current.connect(remote, { terminal_id: remote.terminal_id }); });
    api.openAttachment.mockImplementationOnce((_request, _on_event, signal: AbortSignal) =>
      new Promise((_resolve, reject) => {
        signal.addEventListener("abort", () => reject(authentication_required), { once: true });
      }));
    let reconnecting!: Promise<void>;
    await act(async () => { reconnecting = result.current.reconnect(); });
    expect(api.openAttachment).toHaveBeenCalledTimes(2);
    await act(async () => { await result.current.connect(second); await reconnecting; });
    expect(result.current.state.session).toEqual({ ...second, terminal_size_known: true });
    expect(result.current.state.phase).toBe("attached");
    expect(prepare).toHaveBeenCalledOnce();
  });

  it("preserves a live actor and renderer when its preflight status check fails", async () => {
    const prepare = vi.fn<ManualReconnectRequest>().mockRejectedValue({ code: "ssh_status_timeout", message: "Status unknown" });
    const { result } = setup(prepare);
    await act(async () => { await result.current.connect(remote, { terminal_id: remote.terminal_id }); });
    await emit(checkpoint(result.current.state.attachment_id!, "live screen", "11"));
    const actor = result.current.state.attachment_id;
    await act(async () => { await result.current.reconnect(); });
    expect(result.current.state).toMatchObject({ phase: "attached", attachment_id: actor, message: "Status unknown" });
    expect(renderer.resumeSequence()).toBe("11");
    expect(line(visibleTerminal().terminal)).toBe("live screen");
    expect(api.detachAttachment).not.toHaveBeenCalled();
    act(() => result.current.handleInput(new Uint8Array([65])));
    await waitFor(() => expect(api.sendInput).toHaveBeenCalledWith({ attachment_id: actor, data_base64: "QQ==" }));
  });

  it("resumes automatic backoff after deferred cleanup without forcing host authentication", async () => {
    const prepare = vi.fn<ManualReconnectRequest>().mockResolvedValue(true);
    const { result } = setup(prepare);
    api.openAttachment.mockRejectedValueOnce(authentication_required);
    await act(async () => { await result.current.connect(remote, { terminal_id: remote.terminal_id }); });
    vi.useFakeTimers();
    let finish_cleanup!: () => void;
    api.detachAttachment.mockImplementationOnce(() => new Promise<void>((resolve) => { finish_cleanup = resolve; }));
    vi.spyOn(renderer, "recreate").mockRejectedValueOnce({ code: "remote_connection_timeout", message: "Synthetic service timeout" });
    let reconnecting!: Promise<void>;
    await act(async () => { reconnecting = result.current.reconnect(); });
    expect(result.current.state).toMatchObject({ phase: "error", error_code: "remote_connection_timeout" });
    expect(api.detachAttachment).toHaveBeenCalledOnce();
    await act(async () => { finish_cleanup(); await reconnecting; });
    expect(result.current.state.phase).toBe("retry_wait");
    await act(async () => { await vi.advanceTimersByTimeAsync(250); });
    expect(api.openAttachment).toHaveBeenCalledTimes(3);
    expect(result.current.state.phase).toBe("attached");
    expect(prepare).toHaveBeenCalledOnce();
  });

  it("keeps automatic and component reconnects outside interactive host preparation", async () => {
    const prepare = vi.fn<ManualReconnectRequest>().mockResolvedValue(true);
    const { result } = setup(prepare);
    await act(async () => { await result.current.connect(remote, { terminal_id: remote.terminal_id }); });
    vi.useFakeTimers();
    const first_actor = result.current.state.attachment_id!;
    await act(async () => channels.get(first_actor)!({
      event_type: "attachment_exited", attachment_id: first_actor, reason: "connection_closed",
      exit_code: null, next_sequence: null, received_sequence: "0",
    }));
    await act(async () => { await vi.advanceTimersByTimeAsync(250); });
    const second_actor = result.current.state.attachment_id!;
    await act(async () => {
      const [reconnected] = await reconnectComponentAttachments([second_actor]);
      expect(reconnected.replacement_attachment_id).not.toBeNull();
    });
    expect(api.openAttachment).toHaveBeenCalledTimes(3);
    expect(prepare).not.toHaveBeenCalled();
  });
});

describe("interaction recovery", () => {
  const remote: SessionSummary = { ...first, target: { kind: "ssh", host_id: "fixture", destination: "fixture" } };
  const unavailable = { code: "connection_closed", message: "Connection interrupted" };

  async function interrupt(attachment_id: string) {
    await emit({ event_type: "attachment_exited", attachment_id, reason: "connection_closed",
      exit_code: null, next_sequence: null, received_sequence: "0" });
  }

  it("quietly reconnects once for repeated typing without replaying disconnected input", async () => {
    const prepare = vi.fn<ManualReconnectRequest>().mockResolvedValue(true);
    const original_open = api.openAttachment.getMockImplementation()!;
    api.openAttachment.mockImplementation(async (request: OpenAttachmentRequest, ...args: unknown[]) => {
      const response = await original_open(request, ...args);
      return { ...response, attached: { ...response.attached, session: { ...response.attached.session, target: request.target } } };
    });
    const { result } = renderHook(() => useAttachment(renderer), {
      wrapper: ({ children }: { children: ReactNode }) => <ManualReconnectProvider request={prepare}>{children}</ManualReconnectProvider>,
    });
    await act(async () => { await result.current.connect(remote); });
    vi.useFakeTimers();
    await interrupt(result.current.state.attachment_id!);
    const attempt = result.current.connection_attempt;
    act(() => result.current.handleInput(new Uint8Array([65])));
    await act(async () => {
      await Promise.all([result.current.reconnectOnInteraction(), result.current.reconnectOnInteraction(), result.current.reconnectOnInteraction()]);
    });
    expect(result.current.state.phase).toBe("attached");
    expect(result.current.connection_attempt).toBe(attempt);
    expect(api.openAttachment).toHaveBeenCalledTimes(2);
    expect(prepare).not.toHaveBeenCalled();
    expect(api.sendInput).not.toHaveBeenCalled();
    await act(async () => { result.current.handleInput(new Uint8Array([66])); });
    expect(api.sendInput).toHaveBeenCalledExactlyOnceWith({ attachment_id: result.current.state.attachment_id, data_base64: btoa("B") });
  });

  it.each(["attachment_cancelled", "explicit_detach_failed", "automatic_reconnect_timeout", "ssh_authentication_required", "ssh_authentication_failed", "ssh_host_disconnected", "protocol_version_mismatch", "remote_identity_mismatch", "session_not_found"])(
    "does not wake a session stopped by %s", async (code) => {
      api.openAttachment.mockRejectedValueOnce({ code, message: "Stopped" });
      const { result } = renderHook(() => useAttachment(renderer));
      await act(async () => { await result.current.connect(remote); });
      await act(async () => { await result.current.reconnectOnInteraction(); });
      expect(api.openAttachment).toHaveBeenCalledOnce();
      expect(result.current.state.error_code).toBe(code);
    },
  );

  it("throttles typing retries and preserves the automatic deadline until an explicit reconnect", async () => {
    const original_open = api.openAttachment.getMockImplementation()!;
    const { result } = renderHook(() => useAttachment(renderer));
    await act(async () => { await result.current.connect(first); });
    vi.useFakeTimers();
    await interrupt(result.current.state.attachment_id!);
    api.openAttachment.mockRejectedValue(unavailable);
    await act(async () => { await result.current.reconnectOnInteraction(); });
    expect(api.openAttachment).toHaveBeenCalledTimes(2);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(100);
      await result.current.reconnectOnInteraction();
    });
    expect(api.openAttachment).toHaveBeenCalledTimes(2);
    await act(async () => { await vi.advanceTimersByTimeAsync(28_900); });
    await act(async () => { await result.current.reconnectOnInteraction(); });
    await act(async () => { await vi.advanceTimersByTimeAsync(1_000); });
    expect(result.current.state).toMatchObject({ phase: "error", error_code: "automatic_reconnect_timeout" });
    const count = api.openAttachment.mock.calls.length;
    await act(async () => {
      await result.current.reconnectOnInteraction();
      await vi.advanceTimersByTimeAsync(30_000);
    });
    expect(api.openAttachment).toHaveBeenCalledTimes(count);
    api.openAttachment.mockImplementation(original_open);
    await act(async () => { await result.current.reconnect(); });
    expect(result.current.state.phase).toBe("attached");
    expect(api.openAttachment).toHaveBeenCalledTimes(count + 1);
  });

  it("cancels a stalled automatic open at the deadline and rejects its late success", async () => {
    const { result } = renderHook(() => useAttachment(renderer));
    await act(async () => { await result.current.connect(first); });
    const first_id = result.current.state.attachment_id!;
    await emit(checkpoint(first_id, "still readable"));
    const visible = visibleTerminal();
    const original_open = api.openAttachment.getMockImplementation()!;
    let finish!: () => Promise<void>;
    let signal!: AbortSignal;
    api.openAttachment.mockImplementationOnce((request: OpenAttachmentRequest, on_event: (event: AttachmentEvent) => void, cancellation: AbortSignal) => {
      signal = cancellation;
      return new Promise((resolve) => { finish = async () => resolve(await original_open(request, on_event)); });
    });
    vi.useFakeTimers();
    await interrupt(first_id);
    await act(async () => { await vi.advanceTimersByTimeAsync(250); });
    expect(result.current.state.phase).toBe("reconnecting");
    expect(signal.aborted).toBe(false);
    await act(async () => { await vi.advanceTimersByTimeAsync(29_750); });
    expect(result.current.state).toMatchObject({ phase: "error", error_code: "automatic_reconnect_timeout" });
    expect(signal.aborted).toBe(true);
    expect(visibleTerminal()).toBe(visible);
    expect(line(visible.terminal)).toBe("still readable");
    await act(async () => { await finish(); });
    expect(result.current.state).toMatchObject({ phase: "error", error_code: "automatic_reconnect_timeout", attachment_id: null });
    expect(api.detachAttachment).toHaveBeenCalledWith({ attachment_id: "attachment-1" });
    expect(visibleTerminal()).toBe(visible);
  });

  it("keeps cached output readable until a reconnect's fresh checkpoint replaces it", async () => {
    const { result } = renderHook(() => useAttachment(renderer));
    await act(async () => { await result.current.connect(first); });
    await emit(checkpoint(result.current.state.attachment_id!, "previous screen", "10"));
    const visible = visibleTerminal();
    const recreate = vi.spyOn(renderer, "recreate");
    vi.useFakeTimers();
    await interrupt(result.current.state.attachment_id!);
    await act(async () => { await vi.advanceTimersByTimeAsync(250); });
    expect(result.current.state).toMatchObject({ phase: "attached", has_applied_content: false });
    expect(result.current.has_cached_content).toBe(true);
    expect(recreate).not.toHaveBeenCalled();
    expect(visibleTerminal()).toBe(visible);
    expect(line(visible.terminal)).toBe("previous screen");
    vi.useRealTimers();
    await emit(checkpoint(result.current.state.attachment_id!, "authoritative screen", "20"));
    expect(line(visibleTerminal().terminal)).toBe("authoritative screen");
    expect(renderer.resumeSequence()).toBe("20");
    expect(result.current.state.has_applied_content).toBe(true);
  });

  it("coalesces explicit local reconnects while previous actor cleanup is pending", async () => {
    const { result } = renderHook(() => useAttachment(renderer));
    await act(async () => { await result.current.connect(first); });
    let finish!: () => void;
    api.detachAttachment.mockImplementationOnce(() => new Promise<void>((resolve) => { finish = resolve; }));
    let reconnecting!: Promise<void>;
    await act(async () => {
      reconnecting = result.current.reconnect();
      expect(result.current.reconnect()).toBe(reconnecting);
    });
    expect(api.detachAttachment).toHaveBeenCalledOnce();
    await act(async () => { finish(); await reconnecting; });
    expect(api.openAttachment).toHaveBeenCalledTimes(2);
    expect(result.current.state.phase).toBe("attached");
  });

  it("does not expire a fresh explicit reconnect using the previous automatic deadline", async () => {
    const { result } = renderHook(() => useAttachment(renderer));
    await act(async () => { await result.current.connect(first); });
    const original_open = api.openAttachment.getMockImplementation()!;
    let finish!: () => Promise<void>;
    api.openAttachment.mockImplementationOnce((request: OpenAttachmentRequest, on_event: (event: AttachmentEvent) => void) =>
      new Promise((resolve) => { finish = async () => resolve(await original_open(request, on_event)); }));
    vi.useFakeTimers();
    await interrupt(result.current.state.attachment_id!);
    await act(async () => { await vi.advanceTimersByTimeAsync(29_000); });
    expect(result.current.state.phase).toBe("reconnecting");
    let explicit!: Promise<void>;
    await act(async () => { explicit = result.current.reconnect(); });
    await act(async () => { await vi.advanceTimersByTimeAsync(1_000); });
    expect(result.current.state).toMatchObject({ phase: "reconnecting", error_code: null });
    await act(async () => { await finish(); await explicit; });
    expect(result.current.state.phase).toBe("attached");
  });

  it("bounds a stalled explicit local reconnect and disposes its late actor", async () => {
    const { result } = renderHook(() => useAttachment(renderer));
    await act(async () => { await result.current.connect(first); });
    const original_open = api.openAttachment.getMockImplementation()!;
    let signal!: AbortSignal;
    let finish!: () => Promise<void>;
    api.openAttachment.mockImplementationOnce((request: OpenAttachmentRequest, on_event: (event: AttachmentEvent) => void, cancellation: AbortSignal) => {
      signal = cancellation;
      return new Promise((resolve) => { finish = async () => resolve(await original_open(request, on_event)); });
    });
    vi.useFakeTimers();
    let reconnecting!: Promise<void>;
    await act(async () => { reconnecting = result.current.reconnect(); });
    await act(async () => { await vi.advanceTimersByTimeAsync(29_999); });
    expect(result.current.state.phase).toBe("reconnecting");
    expect(signal.aborted).toBe(false);
    await act(async () => { await vi.advanceTimersByTimeAsync(1); });
    expect(result.current.state).toMatchObject({ phase: "error", error_code: "automatic_reconnect_timeout" });
    expect(signal.aborted).toBe(true);
    await act(async () => { await finish(); await reconnecting; });
    expect(result.current.state).toMatchObject({ phase: "error", error_code: "automatic_reconnect_timeout" });
    expect(api.detachAttachment).toHaveBeenCalledWith({ attachment_id: "attachment-1" });
  });

  it("starts the explicit SSH recovery deadline after interactive authentication finishes", async () => {
    let authenticate!: (ready: boolean) => void;
    const prepare = vi.fn<ManualReconnectRequest>(() => new Promise((resolve) => { authenticate = resolve; }));
    const original_open = api.openAttachment.getMockImplementation()!;
    api.openAttachment.mockImplementation(async (request: OpenAttachmentRequest, ...args: unknown[]) => {
      const response = await original_open(request, ...args);
      return { ...response, attached: { ...response.attached, session: { ...response.attached.session, target: request.target } } };
    });
    const { result } = renderHook(() => useAttachment(renderer), {
      wrapper: ({ children }: { children: ReactNode }) => <ManualReconnectProvider request={prepare}>{children}</ManualReconnectProvider>,
    });
    await act(async () => { await result.current.connect(remote); });
    let signal!: AbortSignal;
    let finish!: () => Promise<void>;
    api.openAttachment.mockImplementationOnce((request: OpenAttachmentRequest, on_event: (event: AttachmentEvent) => void, cancellation: AbortSignal) => {
      signal = cancellation;
      return new Promise((resolve) => { finish = async () => resolve(await original_open(request, on_event)); });
    });
    vi.useFakeTimers();
    let reconnecting!: Promise<void>;
    await act(async () => { reconnecting = result.current.reconnect(); });
    await act(async () => { await vi.advanceTimersByTimeAsync(60_000); });
    expect(result.current.state.phase).toBe("attached");
    expect(api.openAttachment).toHaveBeenCalledOnce();
    await act(async () => { authenticate(true); });
    expect(result.current.state.phase).toBe("reconnecting");
    await act(async () => { await vi.advanceTimersByTimeAsync(29_999); });
    expect(signal.aborted).toBe(false);
    await act(async () => { await vi.advanceTimersByTimeAsync(1); });
    expect(result.current.state).toMatchObject({ phase: "error", error_code: "automatic_reconnect_timeout" });
    expect(signal.aborted).toBe(true);
    expect(prepare.mock.calls[0][1].aborted).toBe(true);
    await act(async () => { await finish(); await reconnecting; });
    expect(result.current.state).toMatchObject({ phase: "error", error_code: "automatic_reconnect_timeout" });
    expect(api.detachAttachment).toHaveBeenCalledWith({ attachment_id: "attachment-1" });
  });
});

describe("connection evidence and transitions", () => {
  it.each([false, true])("rejects a different workspace session before adopting it (recovery: %s)", async (recover) => {
    const original_open = api.openAttachment.getMockImplementation()!;
    const close = vi.fn();
    const adopt = vi.spyOn(renderer, "adoptSession");
    if (recover) {
      vi.useFakeTimers();
      api.openAttachment.mockRejectedValueOnce({ code: "transport_error", message: "Connection unavailable" });
    }
    api.openAttachment.mockImplementationOnce(async (request, on_event, ...rest) => {
      const response = await original_open(request, on_event, ...rest);
      const { attachment_id } = response.attached;
      on_event(checkpoint(attachment_id, "another workspace session"));
      return { attached: { ...response.attached, session: second }, close };
    });

    const { result } = renderHook(() => useAttachment(renderer));
    await act(async () => { await result.current.connect(first, { exact_session_id: true }); });
    if (recover) {
      expect(result.current.state.phase).toBe("retry_wait");
      await act(async () => { await vi.advanceTimersByTimeAsync(250); });
    }

    expect(result.current.state).toMatchObject({
      phase: "error", error_code: "session_not_found", attachment_id: null, session: { session_id: first.session_id },
    });
    expect(formatText("en", result.current.state.message!)).toBe("Session no longer exists");
    expect(api.openAttachment).toHaveBeenCalledTimes(recover ? 2 : 1);
    expect(adopt).not.toHaveBeenCalled();
    expect(api.acknowledgeAttachmentEvent).not.toHaveBeenCalled();
    expect(close).toHaveBeenCalledOnce();
    expect(api.detachAttachment).toHaveBeenCalledExactlyOnceWith({ attachment_id: "attachment-0" });
    adopt.mockRestore();
  });

  it("accepts a resolved leaf of the same workspace session and resumes normal migration after attachment", async () => {
    const original_open = api.openAttachment.getMockImplementation()!;
    api.openAttachment.mockImplementationOnce(async (...args) => {
      const response = await original_open(...args);
      return { ...response, attached: { ...response.attached, session: { ...first, terminal_id: second.terminal_id } } };
    });

    const { result } = renderHook(() => useAttachment(renderer));
    await act(async () => { await result.current.connect(first, { exact_session_id: true }); });
    expect(result.current.state).toMatchObject({
      phase: "attached", session: { session_id: first.session_id, terminal_id: second.terminal_id },
    });
    expect(api.openAttachment.mock.lastCall?.[0].session).toBe(first.session_id);

    await act(async () => { await result.current.reconnect(); });
    expect(api.openAttachment.mock.lastCall?.[0].session).toBe(second.terminal_id);
    expect(result.current.state).toMatchObject({ phase: "attached", session: { session_id: second.session_id } });
  });

  it("resumes the original attachment after transport loss, even without a replay cursor", async () => {
    const { result } = renderHook(() => useAttachment(renderer));
    await act(async () => { await result.current.connect(first); });
    const attachment_id = result.current.state.attachment_id!;
    vi.useFakeTimers();
    await emit({ event_type: "attachment_exited", attachment_id, reason: "connection_closed",
      exit_code: null, next_sequence: null, received_sequence: "0" });
    await act(async () => { await vi.advanceTimersByTimeAsync(250); });

    expect(api.openAttachment.mock.lastCall?.[0]).toMatchObject({
      session: first.terminal_id, resume_attachment_id: attachment_id, resume_from: null,
    });
    expect(api.detachAttachment).not.toHaveBeenCalled();
    expect(result.current.state).toMatchObject({ phase: "attached", input_lease: { owned_by_client: true } });
  });

  it("forgets the saved attachment when closing a disconnected view", async () => {
    const { result } = renderHook(() => useAttachment(renderer));
    await act(async () => { await result.current.connect(first); });
    const attachment_id = result.current.state.attachment_id!;
    vi.useFakeTimers();
    await emit({ event_type: "attachment_exited", attachment_id, reason: "connection_closed",
      exit_code: null, next_sequence: null, received_sequence: "0" });
    await act(async () => { await result.current.detach(); await result.current.connect(first); });

    expect(api.detachAttachment).toHaveBeenCalledWith({ attachment_id });
    expect(api.openAttachment.mock.lastCall?.[0]).not.toHaveProperty("resume_attachment_id");
  });

  it("keeps the previous attachment available after a failed recovery attempt", async () => {
    const { result } = renderHook(() => useAttachment(renderer));
    await act(async () => { await result.current.connect(first); });
    const attachment_id = result.current.state.attachment_id!;
    api.openAttachment.mockRejectedValueOnce({ code: "transport_error", message: "Connection unavailable" });
    vi.useFakeTimers();
    await emit({ event_type: "attachment_exited", attachment_id, reason: "connection_closed",
      exit_code: null, next_sequence: null, received_sequence: "0" });
    await act(async () => { await vi.advanceTimersByTimeAsync(250); });
    expect(result.current.state.phase).toBe("retry_wait");
    await act(async () => { await vi.advanceTimersByTimeAsync(500); });

    expect(api.openAttachment.mock.calls.slice(1).map(([request]) => request.resume_attachment_id))
      .toEqual([attachment_id, attachment_id]);
    expect(result.current.state.phase).toBe("attached");
  });

  it.each(["automatic", "typing"])("keeps focus in other controls during %s recovery", async (trigger) => {
    const { result } = renderHook(() => useAttachment(renderer));
    await act(async () => { await result.current.connect(first); });
    const control = document.createElement("input");
    document.body.append(control);
    control.focus();
    vi.useFakeTimers();
    const attachment_id = result.current.state.attachment_id!;
    await act(async () => channels.get(attachment_id)!({ event_type: "attachment_exited", attachment_id,
      reason: "connection_closed", exit_code: null, next_sequence: null, received_sequence: "0" }));
    if (trigger === "typing") await act(async () => { await result.current.reconnectOnInteraction(); });
    else await act(async () => { await vi.advanceTimersByTimeAsync(250); });
    expect(result.current.state.phase).toBe("attached");
    expect(document.activeElement).toBe(control);
    control.remove();
  });

  it("keeps confirmed exit sticky against events already queued by the same actor", async () => {
    const { result } = renderHook(() => useAttachment(renderer));
    await act(async () => { await result.current.connect(first); });
    const attachment_id = result.current.state.attachment_id!;
    await act(async () => {
      const send = channels.get(attachment_id)!;
      send({ event_type: "session_ended", attachment_id, session_id: first.session_id, exit_code: 7 });
      send({ event_type: "attachment_error", attachment_id, code: "backend_error", message: "Pipe closed" });
      send({ event_type: "attachment_exited", attachment_id, reason: "connection_closed", exit_code: null, next_sequence: null, received_sequence: "0" });
    });
    expect(result.current.state).toMatchObject({ phase: "ended", message: { id: "attachment.exit_code", values: { code: 7 } }, attachment_id: null });
    expect(api.openAttachment).toHaveBeenCalledOnce();
    expect(result.current.state.retry_at_ms).toBeNull();
  });

  it("revokes input and fences late events when a live attachment command fails", async () => {
    const { result } = renderHook(() => useAttachment(renderer));
    await act(async () => { await result.current.connect(first); });
    const attachment_id = result.current.state.attachment_id!;
    api.releaseAttachmentLease.mockRejectedValueOnce({ code: "protocol_version_mismatch", message: "Update required" });
    await act(async () => { await result.current.toggleInputLease(); });
    expect(result.current.state).toMatchObject({ phase: "error", attachment_id: null, input_lease: { owned_by_client: false } });
    expect(api.detachAttachment).toHaveBeenCalledWith({ attachment_id });
    act(() => result.current.handleInput(new Uint8Array([65])));
    expect(api.sendInput).not.toHaveBeenCalled();
    await act(async () => channels.get(attachment_id)!({ event_type: "session_ended", attachment_id, session_id: first.session_id, exit_code: 0 }));
    expect(result.current.state.phase).toBe("error");
  });

  it("disposes and replaces an attachment that stops delivering events", async () => {
    const { result } = renderHook(() => useAttachment(renderer));
    await act(async () => { await result.current.connect(first); });
    const attachment_id = result.current.state.attachment_id!;
    const { close } = await api.openAttachment.mock.results[0].value;
    const stalled = api.openAttachment.mock.calls[0][3];
    await emit(checkpoint(attachment_id, "previous screen", "10"));
    vi.useFakeTimers();

    await act(async () => { stalled(); });
    expect(close).toHaveBeenCalledOnce();
    expect(api.detachAttachment).toHaveBeenCalledExactlyOnceWith({ attachment_id });
    expect(result.current.state).toMatchObject({ phase: "retry_wait", error_code: "attachment_delivery_stalled" });
    await act(async () => { await vi.advanceTimersByTimeAsync(250); });
    expect(api.openAttachment.mock.lastCall?.[0]).toMatchObject({ resume_from: null });
    expect(result.current.state.phase).toBe("attached");

    await act(async () => { stalled(); });
    expect(result.current.state.phase).toBe("attached");
    expect(api.detachAttachment).toHaveBeenCalledTimes(1);
  });

  it.each(["sendInput", "releaseAttachmentLease"] as const)("waits for the exit event when %s races with disconnect", async (command) => {
    const { result } = renderHook(() => useAttachment(renderer));
    await act(async () => { await result.current.connect(first); });
    const attachment_id = result.current.state.attachment_id!;
    api[command].mockRejectedValueOnce({ code: "attachment_closing", message: "Attachment transport has closed" });
    await act(async () => {
      if (command === "sendInput") result.current.handleInput(new Uint8Array([65]));
      else await result.current.toggleInputLease();
    });
    expect(api[command]).toHaveBeenCalledOnce();
    expect(api.detachAttachment).not.toHaveBeenCalled();
    vi.useFakeTimers();
    await emit({ event_type: "attachment_exited", attachment_id, reason: "connection_closed",
      exit_code: null, next_sequence: null, received_sequence: "0" });
    await act(async () => { await vi.advanceTimersByTimeAsync(250); });

    expect(api.openAttachment.mock.lastCall?.[0]).toMatchObject({ resume_attachment_id: attachment_id });
    expect(result.current.state.phase).toBe("attached");
  });

  it("addresses only the displayed request and never forwards lender keystrokes", async () => {
    const store = new NotificationStore();
    const { result } = renderHook(() => {
      const attachment = useAttachment(renderer);
      useAttachmentNotifications(attachment);
      return attachment;
    }, { wrapper: ({ children }) => <NotificationProvider store={store}>{children}</NotificationProvider> });
    await act(async () => { await result.current.connect(first); });
    const attachment_id = result.current.state.attachment_id!;
    const base = { event_type: "lease_status", attachment_id, lease: "input", notification: true } as const;
    const pending = { request_id: 41, requester: "agent", by_client: false, remaining_ms: 4900,
      request: { mode: "borrow", timeout: { duration_ms: 20000 } } } as const;
    const initial = { held: true, owned_by_client: true, input_control: { revision: 2, pending } };
    await emit({ ...base, status: initial });
    expect(store.snapshot().entries[0]).toMatchObject({ toast_visible: true, title: { id: "pane.input_borrow_duration" } });
    const firstDecision = result.current.toggleInputLease;
    await act(async () => { await firstDecision(); });
    expect(api.respondAttachmentInput).toHaveBeenLastCalledWith({ attachment_id, request_id: 41, decision: "decline" });
    await emit({ ...base, status: { ...initial, input_control: { revision: 2, pending: { ...pending, request_id: 42 } } } });
    await act(async () => { await firstDecision("allow"); });
    expect(api.respondAttachmentInput).toHaveBeenCalledOnce();
    await act(async () => { await result.current.toggleInputLease("allow"); });
    expect(api.respondAttachmentInput).toHaveBeenLastCalledWith({ attachment_id, request_id: 42, decision: "allow" });
    await emit({ ...base, status: { held: true, owned_by_client: false, input_control: {
      revision: 3, borrowed: { lent_by_client: true, timeout: pending.request.timeout, remaining_ms: 20000 },
    } } });
    expect(store.snapshot().entries[0].toast_visible).toBe(false);
    act(() => result.current.handleInput(Uint8Array.of(97)));
    expect(api.sendInput).not.toHaveBeenCalled();
    expect(api.acquireAttachmentLease).not.toHaveBeenCalled();
    await act(async () => { await result.current.toggleInputLease(); });
    expect(api.acquireAttachmentLease).toHaveBeenCalledExactlyOnceWith({ attachment_id, lease: "input" });
    await emit({ ...base, notification: false, status: { ...initial, input_control: { revision: 4 } } });
    act(() => result.current.handleInput(Uint8Array.of(98), true));
    expect(api.sendInput).toHaveBeenCalledExactlyOnceWith({ attachment_id, data_base64: "Yg==", input_revision: 4, terminal_reply: true });
    expect(api.releaseAttachmentLease).not.toHaveBeenCalled();
  });

  it("makes a pending takeover cancellable without treating the acknowledgement as a denial", async () => {
    const { result } = renderHook(() => useAttachment(renderer));
    await act(async () => { await result.current.connect(first); });
    const attachment_id = result.current.state.attachment_id!;
    const base = { event_type: "lease_status", attachment_id, lease: "input" } as const;
    const status = { held: true, owned_by_client: false };
    await emit({ ...base, status, notification: true });
    await act(async () => { await result.current.toggleInputLease(); });
    const pending = { request_id: 5, requester: "me", by_client: true, remaining_ms: 5000, request: { mode: "acquire" } } as const;
    await emit({ ...base, status: { ...status, input_control: { revision: 0, pending } } });
    expect(result.current.state.input_lease_request).toBeUndefined();
    await act(async () => { await result.current.toggleInputLease(); });
    expect(api.respondAttachmentInput).toHaveBeenCalledExactlyOnceWith({ attachment_id, request_id: 5, decision: "cancel" });
    expect(api.acquireAttachmentLease).toHaveBeenCalledOnce();
  });

  it("keeps explicit input denials at the input control and allows a new request after the reply", async () => {
    const store = new NotificationStore();
    const { result } = renderHook(() => {
      const attachment = useAttachment(renderer);
      useAttachmentNotifications(attachment);
      return attachment;
    }, { wrapper: ({ children }) => <NotificationProvider store={store}>{children}</NotificationProvider> });
    const open = api.openAttachment.getMockImplementation()!;
    const held_elsewhere = { held: true, owned_by_client: false };
    api.openAttachment.mockImplementationOnce(async (...args) => {
      const response = await open(...args);
      response.attached.input_lease = held_elsewhere;
      return response;
    });
    await act(async () => { await result.current.connect(first); });
    const attachment_id = result.current.state.attachment_id!;
    const input_status = { event_type: "lease_status", attachment_id, lease: "input", status: held_elsewhere } as const;
    expect(store.snapshot().entries).toEqual([]);

    await act(async () => {
      await result.current.toggleInputLease();
      await result.current.toggleInputLease();
    });
    expect(api.acquireAttachmentLease).toHaveBeenCalledExactlyOnceWith({ attachment_id, lease: "input" });
    await emit({ ...input_status, notification: true });
    expect(result.current.state.input_lease_request?.status).toBe("pending");
    expect(store.snapshot().entries).toEqual([]);

    await emit(input_status);
    expect(result.current.state.input_lease_request?.status).toBe("denied");
    expect(store.snapshot().entries).toEqual([]);

    await act(async () => { await result.current.toggleInputLease(); });
    await emit(input_status);
    expect(api.acquireAttachmentLease).toHaveBeenCalledTimes(2);
    expect(result.current.state.input_lease_request?.status).toBe("denied");
    expect(store.snapshot().entries).toEqual([]);

    await act(async () => { await result.current.toggleInputLease(); });
    await emit({ ...input_status, status: { held: true, owned_by_client: true } });
    expect(result.current.state.input_lease.owned_by_client).toBe(true);
    expect(result.current.state.input_lease_request).toBeUndefined();
    expect(store.snapshot().entries).toEqual([]);
  });

  it.each([
    ["layout_lease_required", "layout"],
    ["input_lease_required", "input"],
  ] as const)("keeps a server %s failure at its owning control", async (code, message_kind) => {
    const store = new NotificationStore();
    const { result } = renderHook(() => {
      const attachment = useAttachment(renderer);
      useAttachmentNotifications(attachment);
      return attachment;
    }, { wrapper: ({ children }) => <NotificationProvider store={store}>{children}</NotificationProvider> });
    await act(async () => { await result.current.connect(first); });
    const message = "Another attachment owns the requested control.";
    await emit({ event_type: "server_error", attachment_id: result.current.state.attachment_id!, code, message });
    expect(result.current.state).toMatchObject({ phase: "attached", message, message_kind });
    expect(store.snapshot().entries).toEqual([]);
  });

  it("ignores a stale input action after ownership or the attachment changes", async () => {
    const { result } = renderHook(() => useAttachment(renderer));
    await act(async () => { await result.current.connect(first); });
    const release = result.current.toggleInputLease;
    const attachment_id = result.current.state.attachment_id!;
    await emit({ event_type: "lease_status", attachment_id, lease: "input",
      status: { held: false, owned_by_client: false }, notification: true });
    await act(async () => { await release(); });
    expect(api.acquireAttachmentLease).not.toHaveBeenCalled();
    await act(async () => { await result.current.connect(second); });
    expect(result.current.state.input_lease.owned_by_client).toBe(true);
    await act(async () => { await release(); });
    expect(api.releaseAttachmentLease).not.toHaveBeenCalled();
    expect(result.current.state.input_lease_request).toBeUndefined();
  });

  it("clears pending input requests on release and attachment replacement", async () => {
    const { result } = renderHook(() => useAttachment(renderer));
    await act(async () => { await result.current.connect(first); });
    const attachment_id = result.current.state.attachment_id!;
    await act(async () => { await result.current.toggleInputLease(); });
    expect(api.releaseAttachmentLease).toHaveBeenCalledExactlyOnceWith({ attachment_id, lease: "input" });
    const status = { event_type: "lease_status", attachment_id, lease: "input", status: { held: true, owned_by_client: false } } as const;
    await emit(status);
    expect(result.current.state.input_lease_request).toBeUndefined();
    await act(async () => { await result.current.toggleInputLease(); });
    expect(result.current.state.input_lease_request?.status).toBe("pending");
    await act(async () => { await result.current.connect(second); });
    await emit(status);
    expect(result.current.state.input_lease_request).toBeUndefined();
    expect(result.current.state.input_lease.owned_by_client).toBe(true);
  });

  it("records retry wait separately and reconnects even when there is no replay cursor", async () => {
    const { result } = renderHook(() => useAttachment(renderer));
    await act(async () => { await result.current.connect(first); });
    vi.useFakeTimers();
    const attachment_id = result.current.state.attachment_id!;
    api.openAttachment.mockImplementationOnce(() => new Promise(() => {}));
    await act(async () => channels.get(attachment_id)!({ event_type: "attachment_exited", attachment_id, reason: "connection_closed", exit_code: null, next_sequence: null, received_sequence: "0" }));
    expect(result.current.state).toMatchObject({ phase: "retry_wait", attachment_id: null, retry_at_ms: Date.now() + 250 });
    await act(async () => { await vi.advanceTimersByTimeAsync(250); });
    expect(api.openAttachment).toHaveBeenCalledTimes(2);
    expect(result.current.state).toMatchObject({ phase: "reconnecting", retry_at_ms: null });
  });

  it("releases a successful native open if the renderer cannot adopt it", async () => {
    vi.spyOn(renderer, "recreate").mockRejectedValueOnce({ code: "local_cache_failed", message: "Renderer unavailable" });
    const { result } = renderHook(() => useAttachment(renderer));
    await act(async () => { await result.current.connect(first); });
    expect(result.current.state).toMatchObject({ phase: "error", attachment_id: null });
    expect(api.detachAttachment).toHaveBeenCalledWith({ attachment_id: "attachment-0" });
  });

  it("counts healthy time across resizes before resetting the retry budget", async () => {
    const { result } = renderHook(() => useAttachment(renderer));
    await act(async () => { await result.current.connect(first); });
    vi.spyOn(renderer, "recreate").mockResolvedValue(undefined);
    vi.spyOn(renderer, "resize").mockResolvedValue(undefined);
    vi.useFakeTimers();
    const close = async () => {
      const attachment_id = result.current.state.attachment_id!;
      await act(async () => channels.get(attachment_id)!({ event_type: "attachment_exited", attachment_id, reason: "connection_closed", exit_code: null, next_sequence: null, received_sequence: "0" }));
    };
    await close();
    await act(async () => { await vi.advanceTimersByTimeAsync(250); });
    expect(result.current.state.phase).toBe("attached");
    await act(async () => { await vi.advanceTimersByTimeAsync(20_000); });
    const attachment_id = result.current.state.attachment_id!;
    await act(async () => channels.get(attachment_id)!({ event_type: "pty_geometry_changed", attachment_id, event_id: "resize", observed_sequence: "0", terminal_size: { ...size, columns: 100 } }));
    await act(async () => { await vi.advanceTimersByTimeAsync(10_000); });
    await close();
    expect(result.current.state).toMatchObject({ phase: "retry_wait", retry_at_ms: Date.now() + 250 });
  });
});

function renderPaneAttachment() {
  const pane_renderer = new XtermRenderer(document.createElement("div"), () => undefined, size);
  pane_renderers.push(pane_renderer);
  return renderHook(() => useAttachment(pane_renderer));
}

describe("pending remote attachments", () => {
  it("reconnects a native-selected attachment with a real replacement ID while preserving other panes", async () => {
    const root = renderHook(() => useAttachment(renderer));
    const pane = renderPaneAttachment();
    await act(async () => { await root.result.current.connect(first); await pane.result.current.connect(second); });
    const selected = root.result.current.state.attachment_id!;
    const other = pane.result.current.state.attachment_id;
    let results!: Awaited<ReturnType<typeof reconnectComponentAttachments>>;
    await act(async () => { results = await reconnectComponentAttachments([selected]); });
    expect(results).toEqual([{ attachment_id: selected, replacement_attachment_id: root.result.current.state.attachment_id, error: null }]);
    expect(root.result.current.state.attachment_id).not.toBe(selected);
    expect(api.detachAttachment).toHaveBeenCalledWith({ attachment_id: selected });
    expect(pane.result.current.state.attachment_id).toBe(other);
    expect(api.detachAttachment).not.toHaveBeenCalledWith({ attachment_id: other });
  });

  it("invalidates mounted root and pane owners after a committed daemon reset", async () => {
    const root = renderHook(() => useAttachment(renderer));
    const pane = renderPaneAttachment();
    await act(async () => { await root.result.current.connect(first); await pane.result.current.connect(second); });
    act(() => { resetComponentAttachments({ scope: "local", host_ids: [], session_ids: [], attachment_ids: [] }); });
    expect(root.result.current.state.phase).toBe("idle");
    expect(pane.result.current.state.phase).toBe("idle");
    expect(root.result.current.state.session).toBeNull();
    expect(pane.result.current.state.session).toBeNull();
  });

  it("sizes the view without treating an individual pane geometry event as a canvas resize", async () => {
    const open = api.openAttachment.getMockImplementation()!;
    api.openAttachment.mockImplementation(async (...args) => {
      const result = await open(...args);
      result.attached.layout_lease = { held: true, owned_by_client: true };
      return result;
    });
    let measure!: (size: { columns: number; rows: number }) => void;
    vi.spyOn(renderer, "observeDimensions").mockImplementation((callback) => { measure = callback; return () => {}; });
    const { result } = renderHook(() => useAttachment(renderer, true));
    await act(async () => { await result.current.connect(first); });
    expect(api.openAttachment.mock.lastCall?.[0].request_layout_lease).toBe(true);
    act(() => measure({ columns: 100, rows: 40 }));
    await waitFor(() => expect(api.resizeAttachment).toHaveBeenCalledExactlyOnceWith({ attachment_id: "attachment-0", terminal_size: { ...size, columns: 100, rows: 40 } }));
    await emit({ event_type: "pty_geometry_changed", attachment_id: "attachment-0", event_id: "pane-resized", terminal_size: { ...size, columns: 50, rows: 40 }, observed_sequence: "0" });
    act(() => measure({ columns: 100, rows: 40 }));
    await act(async () => { await new Promise((resolve) => setTimeout(resolve, 100)); });
    expect(api.resizeAttachment).toHaveBeenCalledTimes(1);
    expect(result.current.state.session?.terminal_size.columns).toBe(50);
  });

  it("releases only this renderer's attachment before opening its replacement", async () => {
    const { result } = renderHook(() => useAttachment(renderer));
    await act(async () => { await result.current.connect(first); });
    const previous_id = result.current.state.attachment_id;
    let finish!: () => void;
    api.detachAttachment.mockImplementationOnce(() => new Promise<void>((resolve) => { finish = resolve; }));
    let switching!: Promise<void>;
    await act(async () => { switching = result.current.connect(second); });
    expect(api.detachAttachment).toHaveBeenCalledExactlyOnceWith({ attachment_id: previous_id });
    expect(api.openAttachment).toHaveBeenCalledTimes(1);
    await act(async () => { finish(); await switching; });
    expect(api.openAttachment).toHaveBeenCalledTimes(2);
    expect(result.current.state.session?.session_id).toBe(second.session_id);
  });

  const remote: SessionSummary = {
    ...first,
    target: { kind: "ssh", destination: "offline-host" },
  };

  function stallNextOpen() {
    const aborted = vi.fn();
    api.openAttachment.mockImplementationOnce((_request, _on_event, signal: AbortSignal) =>
      new Promise((_resolve, reject) => {
        signal.addEventListener("abort", () => {
          aborted();
          reject({ code: "attachment_cancelled", message: "Cancelled" });
        }, { once: true });
      }),
    );
    return aborted;
  }

  it("switches to a local session without waiting for the stalled SSH connection", async () => {
    const aborted = stallNextOpen();
    const { result } = renderHook(() => useAttachment(renderer));
    let opening!: Promise<void>;
    await act(async () => { opening = result.current.connect(remote); });
    expect(result.current.state.phase).toBe("connecting");

    await act(async () => {
      await result.current.connect(second);
      await opening;
    });
    expect(aborted).toHaveBeenCalledOnce();
    expect(result.current.state.phase).toBe("attached");
    expect(result.current.state.session).toEqual({ ...second, terminal_size_known: true });
    expect(result.current.state.error_code).toBeNull();
    await act(async () => { result.current.handleInput(new TextEncoder().encode("pwd\r")); });
    await waitFor(() => expect(api.sendInput).toHaveBeenCalled());
  });

  it.each(["disconnect", "forget", "restart"])("cancels a pending open on %s", async (action) => {
    const aborted = stallNextOpen();
    const { result } = renderHook(() => useAttachment(renderer));
    let opening!: Promise<void>;
    await act(async () => { opening = result.current.connect(remote); });
    await act(async () => {
      if (action === "disconnect") await result.current.detach();
      else if (action === "forget") result.current.cancelPendingConnection(remote);
      else result.current.resetAfterDaemonRestart();
      await opening;
    });
    expect(aborted).toHaveBeenCalledOnce();
    expect(result.current.state.phase).toBe("idle");
    expect(result.current.state.session).toBeNull();
    expect(result.current.state.error_code).toBeNull();
  });

  it("cancels the pending native open when the hook unmounts", async () => {
    const aborted = stallNextOpen();
    const { result, unmount } = renderHook(() => useAttachment(renderer));
    let opening!: Promise<void>;
    await act(async () => { opening = result.current.connect(remote); });
    unmount();
    await opening;
    expect(aborted).toHaveBeenCalledOnce();
  });
});

describe("opened session cache", () => {
  it("preserves confirmed truncation across a delta-only reconnect until a fresh checkpoint proves recovery", async () => {
    vi.spyOn(renderer, "syncHistory").mockResolvedValue(true);
    const { result } = renderHook(() => useAttachment(renderer));
    await act(async () => { await result.current.connect(first, { terminal_id: first.terminal_id }); });
    const initial = withHistoryManifest(checkpoint(result.current.state.attachment_id!, "retained", "10"));
    initial.history_manifest!.truncated = true;
    await emit(initial);
    await emit(syncedHistory(initial));
    expect(result.current.state).toMatchObject({ history_loading: false, history_gap: false, history_limited: true });
    vi.useFakeTimers();
    await emit({ event_type: "attachment_exited", attachment_id: initial.attachment_id, reason: "connection_closed",
      exit_code: null, next_sequence: "10", received_sequence: "10" });
    await act(async () => { await vi.advanceTimersByTimeAsync(250); });
    expect(api.openAttachment.mock.lastCall?.[0].resume_from).toBe("10");
    expect(result.current.state).toMatchObject({ phase: "attached", history_loading: false, history_gap: false, history_limited: true });
    vi.useRealTimers();
    await emit(checkpoint(result.current.state.attachment_id!, "complete replacement", "20"));
    expect(result.current.state).toMatchObject({ history_loading: false, history_gap: false, history_limited: false });
  });

  it.each(["connection loss", "explicit reconnect", "session switch"])("requires a fresh checkpoint after unfinished history is interrupted by %s", async (interruption) => {
    const { result } = renderHook(() => useAttachment(renderer));
    await act(async () => { await result.current.connect(first, { terminal_id: first.terminal_id }); });
    const initial = withHistoryManifest(checkpoint(result.current.state.attachment_id!, "retained", "10"));
    initial.history_manifest!.first_line = "1";
    await emit(initial);
    expect(result.current.state.history_loading).toBe(true);
    expect(renderer.resumeSequence()).toBe("10");
    if (interruption === "connection loss") {
      vi.useFakeTimers();
      await emit({ event_type: "attachment_exited", attachment_id: initial.attachment_id, reason: "connection_closed",
        exit_code: null, next_sequence: "10", received_sequence: "10" });
      await act(async () => { await vi.advanceTimersByTimeAsync(250); });
      vi.useRealTimers();
    } else if (interruption === "explicit reconnect") {
      await act(async () => { await result.current.reconnect(); });
    } else {
      await act(async () => { await result.current.connect(second, { terminal_id: second.terminal_id }); });
      await act(async () => { await result.current.connect(first, { terminal_id: first.terminal_id }); });
    }
    expect(api.openAttachment.mock.lastCall?.[0]).toMatchObject({ session: first.terminal_id, resume_from: null });
    expect(renderer.resumeSequence()).toBeNull();
    expect(result.current.state).toMatchObject({ phase: "attached", history_loading: true });
    await emit(checkpoint(result.current.state.attachment_id!, "complete replacement", "20"));
    expect(result.current.state).toMatchObject({ history_loading: false, history_gap: false });
  });

  it.each(["0", "5"])("preserves a root attachment's screen and history across network reconnect at sequence %s", async (sequence) => {
    const { result } = renderHook(() => useAttachment(renderer));
    await act(async () => { await result.current.connect(first); });
    const initial = checkpoint(result.current.state.attachment_id!, "\u001b[2J\u001b[Hold screen", sequence);
    initial.history.lines = ["previous history"];
    await emit(initial);
    const saved = visibleTerminal();
    expect(line(saved.terminal, 0)).toBe("previous history");
    expect(line(saved.terminal, saved.terminal.buffer.active.baseY)).toBe("old screen");

    await emit({ event_type: "attachment_exited", attachment_id: initial.attachment_id, reason: "connection_closed", exit_code: null, next_sequence: sequence, received_sequence: sequence });
    await waitFor(() => expect(api.openAttachment).toHaveBeenCalledTimes(2));
    await waitFor(() => expect(result.current.state.phase).toBe("attached"));
    expect(api.openAttachment.mock.lastCall?.[0]).toMatchObject({ session: first.terminal_id, resume_from: sequence });
    expect(result.current.state.history_loading).toBe(false);
    expect(visibleTerminal() === saved).toBe(true);
    expect(saved.dispose).not.toHaveBeenCalled();
    await emit(output(result.current.state.attachment_id!, Number(sequence), " and new output"));
    expect(line(saved.terminal, 0)).toBe("previous history");
    expect(line(saved.terminal, saved.terminal.buffer.active.baseY)).toBe("old screen and new output");
  });

  it("preserves an alternate screen and its cursor-positioned updates on network reconnect", async () => {
    const { result } = renderHook(() => useAttachment(renderer));
    await act(async () => { await result.current.connect(first); });
    const initial = checkpoint(result.current.state.attachment_id!, "\u001b[2J\u001b[Hshell screen\u001b[?1049h\u001b[Hscreen header\u001b[10;20Hold", "5");
    initial.history.lines = ["previous history"];
    await emit(initial);
    const saved = visibleTerminal();
    expect(saved.terminal.buffer.active.type).toBe("alternate");
    await emit({ event_type: "attachment_exited", attachment_id: initial.attachment_id, reason: "connection_closed", exit_code: null, next_sequence: "5", received_sequence: "5" });
    await waitFor(() => expect(api.openAttachment).toHaveBeenCalledTimes(2));
    await waitFor(() => expect(result.current.state.phase).toBe("attached"));
    await emit(output(result.current.state.attachment_id!, 5, "\u001b[10;20Hnew"));
    expect(visibleTerminal() === saved).toBe(true);
    expect(saved.terminal.buffer.active.type).toBe("alternate");
    expect(line(saved.terminal)).toBe("screen header");
    expect(line(saved.terminal, 9)).toBe(`${" ".repeat(19)}new`);
    expect(saved.terminal.buffer.normal.getLine(0)?.translateToString(true)).toBe("previous history");
    expect(saved.dispose).not.toHaveBeenCalled();
  });

  it.each(["invalidated", "replaced", "ahead"])("requests a checkpoint when the retained renderer cursor was %s", async (change) => {
    const { result } = renderHook(() => useAttachment(renderer));
    await act(async () => { await result.current.connect(first, { terminal_id: first.terminal_id }); });
    const attachment_id = result.current.state.attachment_id!;
    await emit(checkpoint(attachment_id, "old screen", "5"));
    await emit({ event_type: "attachment_exited", attachment_id, reason: "connection_closed", exit_code: null, next_sequence: "5", received_sequence: "5" });
    if (change === "invalidated") renderer.invalidateResumeSequence();
    else if (change === "replaced") renderer.retainSessions(new Set());
    else await renderer.write(new TextEncoder().encode(" unacknowledged"), "7");

    await act(async () => { await result.current.reconnect(); });
    expect(api.openAttachment.mock.lastCall?.[0]).toMatchObject({ session: first.terminal_id, resume_from: null });
    await emit(checkpoint(result.current.state.attachment_id!, "authoritative screen", "9"));
    expect(line(visibleTerminal().terminal)).toBe("authoritative screen");
  });

  it.each(["moved pane", "lost cache"])("retries once with a checkpoint after adopting a response with a %s", async (change) => {
    const { result } = renderHook(() => useAttachment(renderer));
    await act(async () => { await result.current.connect(first, { terminal_id: first.terminal_id }); });
    await emit(checkpoint("attachment-0", "old screen", "5"));
    await emit({ event_type: "attachment_exited", attachment_id: "attachment-0", reason: "connection_closed", exit_code: null, next_sequence: "5", received_sequence: "5" });
    const authoritative = change === "moved pane" ? { ...first, session_id: "promoted", view_id: "promoted-view" } : first;
    const open = api.openAttachment.getMockImplementation()!;
    api.openAttachment.mockImplementation(async (...args) => {
      const response = await open(...args);
      response.attached.session = authoritative;
      const attachment_id = response.attached.attachment_id;
      if (args[0].resume_from !== null) {
        if (change === "lost cache") renderer.retainSessions(new Set());
        args[1]({ event_type: "advance", kind: "raw", attachment_id, event_id: "rejected-delta", sequence_start: "5", sequence_end: "8", data_base64: btoa("wrong delta") });
      } else args[1](checkpoint(attachment_id, "authoritative screen", "9"));
      return response;
    });

    await act(async () => { await result.current.reconnect(); });
    await waitFor(() => expect(result.current.state.has_applied_content).toBe(true));
    expect(renderer.resumeSequence()).toBe("9");
    expect(api.openAttachment.mock.calls.slice(1).map(([request]) => ({ session: request.session, resume_from: request.resume_from }))).toEqual([
      { session: first.terminal_id, resume_from: "5" },
      { session: first.terminal_id, resume_from: null },
    ]);
    expect(api.detachAttachment).toHaveBeenCalledExactlyOnceWith({ attachment_id: "attachment-1" });
    expect(result.current.state.session?.session_id).toBe(authoritative.session_id);
    expect(line(visibleTerminal().terminal)).toBe("authoritative screen");
    await act(async () => { channels.get("attachment-1")!(checkpoint("attachment-1", "late rejected screen", "10")); });
    expect(line(visibleTerminal().terminal)).toBe("authoritative screen");
    expect(api.acknowledgeAttachmentEvent.mock.calls.map(([request]) => request.attachment_id)).not.toContain("attachment-1");
  });

  it("cancels the checkpoint fallback while detaching its rejected stream", async () => {
    const { result } = renderHook(() => useAttachment(renderer));
    await act(async () => { await result.current.connect(first, { terminal_id: first.terminal_id }); });
    await emit(checkpoint("attachment-0", "old screen", "5"));
    await emit({ event_type: "attachment_exited", attachment_id: "attachment-0", reason: "connection_closed", exit_code: null, next_sequence: "5", received_sequence: "5" });
    const open = api.openAttachment.getMockImplementation()!;
    api.openAttachment.mockImplementationOnce(async (...args) => {
      const response = await open(...args);
      renderer.retainSessions(new Set());
      return response;
    });
    let finishDetach!: () => void;
    api.detachAttachment.mockImplementationOnce(() => new Promise<void>((resolve) => { finishDetach = resolve; }));
    let reconnecting!: Promise<void>;
    await act(async () => { reconnecting = result.current.reconnect(); });
    await waitFor(() => expect(api.detachAttachment).toHaveBeenCalledWith({ attachment_id: "attachment-1" }));
    await act(async () => { await result.current.detach(); finishDetach(); await reconnecting; });
    expect(api.openAttachment).toHaveBeenCalledTimes(2);
    expect(result.current.state.phase).toBe("idle");
  });

  it("resolves root opens afresh instead of reusing a stale terminal ID or sequence", async () => {
    const { result } = renderHook(() => useAttachment(renderer));
    await act(async () => { await result.current.connect(first, { terminal_id: first.terminal_id }); });
    await emit(checkpoint(result.current.state.attachment_id!, "old-terminal", "40"));
    await act(async () => { await result.current.connect(first); });
    expect(api.openAttachment.mock.lastCall?.[0]).toMatchObject({ session: "first", resume_from: null });
  });

  it("invalidates the cached output cursor when selecting another terminal in the same root", async () => {
    renderer.activateSession(first);
    await renderer.write(new TextEncoder().encode("first terminal"), "40");
    const previous = visibleTerminal();
    renderer.activateSession({ ...first, terminal_id: "replacement-terminal" });
    expect(renderer.resumeSequence()).toBeNull();
    expect(visibleTerminal()).not.toBe(previous);
    await waitFor(() => expect(previous.dispose).toHaveBeenCalledOnce());
  });

  it("moves an alias cache to the recovered host ID with its buffer and resume cursor", async () => {
    const previous: SessionSummary = {
      ...first,
      target: { kind: "ssh", host_id: "alias", destination: "new-ip" },
    };
    const recovered: SessionSummary = {
      ...previous,
      target: { kind: "ssh", host_id: "canonical", destination: "new-ip" },
    };
    renderer.activateSession(previous);
    await renderer.write(new TextEncoder().encode("cached remote output"), "20");
    const cached = visibleTerminal();
    renderer.remapSessions(new Map([[sessionKey(previous), sessionKey(recovered)]]));
    renderer.retainSessions(new Set([sessionKey(recovered)]));
    renderer.activateSession(recovered);
    expect(visibleTerminal()).toBe(cached);
    expect(line(cached.terminal)).toBe("cached remote output");
    expect(renderer.resumeSequence()).toBe("20");
    expect(cached.dispose).not.toHaveBeenCalled();
  });

  it("reactivates the same buffer and resumes only missing output, including sequence zero", async () => {
    const { result } = renderHook(() => useAttachment(renderer));
    await act(async () => { await result.current.connect(first, { terminal_id: first.terminal_id }); });
    await emit(checkpoint(result.current.state.attachment_id!, "first"));
    const saved = visibleTerminal();

    await act(async () => { await result.current.connect(second, { terminal_id: second.terminal_id }); });
    await emit(checkpoint(result.current.state.attachment_id!, "second"));
    const instance_count = xterm.instances.length;
    const open = api.openAttachment.getMockImplementation()!;
    let finish_open!: () => void;
    const pending_open = new Promise<void>((resolve) => { finish_open = resolve; });
    api.openAttachment.mockImplementationOnce(async (...args) => {
      await pending_open;
      return open(...args);
    });
    let returning!: Promise<void>;
    await act(async () => { returning = result.current.connect(first, { terminal_id: first.terminal_id }); });

    // The cached view is already visible while the transport is still opening.
    expect(visibleTerminal()).toBe(saved);
    expect(line(saved.terminal)).toBe("first");
    expect(result.current.state.phase).toBe("connecting");
    expect(result.current.state.has_applied_content).toBe(true);
    expect(renderer.resumeSequence()).toBe("0");
    await act(async () => {
      finish_open();
      await returning;
    });
    expect(saved.dispose).not.toHaveBeenCalled();
    expect(xterm.instances).toHaveLength(instance_count);
    expect(api.openAttachment.mock.lastCall?.[0]).toMatchObject({ session: "first-terminal", resume_from: "0" });
    expect(result.current.state.has_applied_content).toBe(true);
    expect(renderer.resumeSequence()).toBe("0");
    await emit({
      event_type: "advance", kind: "raw",
      attachment_id: result.current.state.attachment_id!,
      event_id: "missed-output",
      sequence_start: "0",
      sequence_end: "5",
      data_base64: btoa(" tail"),
    });
    expect(line(saved.terminal)).toBe("first tail");
  });

  it("preserves an incomplete UTF-8 character across deactivation", async () => {
    const { result } = renderHook(() => useAttachment(renderer));
    await act(async () => { await result.current.connect(first, { terminal_id: first.terminal_id }); });
    await emit(checkpoint(result.current.state.attachment_id!, "amount: "));
    const saved = visibleTerminal();
    await emit({
      event_type: "advance", kind: "raw",
      attachment_id: result.current.state.attachment_id!,
      event_id: "partial-utf8",
      sequence_start: "0",
      sequence_end: "2",
      data_base64: btoa(String.fromCharCode(0xe2, 0x82)),
    });
    await act(async () => { await result.current.connect(second, { terminal_id: second.terminal_id }); });
    await act(async () => { await result.current.connect(first, { terminal_id: first.terminal_id }); });
    expect(api.openAttachment.mock.lastCall?.[0].resume_from).toBe("2");
    await emit({
      event_type: "advance", kind: "raw",
      attachment_id: result.current.state.attachment_id!,
      event_id: "remaining-utf8",
      sequence_start: "2",
      sequence_end: "3",
      data_base64: btoa(String.fromCharCode(0xac)),
    });
    expect(line(saved.terminal)).toBe("amount: €");
  });

  it("finishes an in-flight write before choosing the cached resume position", async () => {
    const { result } = renderHook(() => useAttachment(renderer));
    await act(async () => { await result.current.connect(first, { terminal_id: first.terminal_id }); });
    await emit(checkpoint(result.current.state.attachment_id!, "first"));
    const saved = visibleTerminal();
    const write = saved.terminal.write.bind(saved.terminal);
    let finish: (() => void) | undefined;
    vi.spyOn(saved.terminal, "write").mockImplementation((data, callback) => {
      finish = () => write(data, callback);
    });
    const old_attachment = result.current.state.attachment_id!;
    await act(async () => {
      channels.get(old_attachment)!({
        event_type: "advance", kind: "raw",
        attachment_id: old_attachment,
        event_id: "in-flight",
        sequence_start: "0",
        sequence_end: "1",
        data_base64: btoa("!"),
      });
    });
    expect(finish).toBeDefined();
    let switching: Promise<void>;
    let returning: Promise<void>;
    await act(async () => {
      switching = result.current.connect(second, { terminal_id: second.terminal_id });
      returning = result.current.connect(first, { terminal_id: first.terminal_id });
    });
    expect(visibleTerminal()).toBe(saved);
    await act(async () => {
      finish!();
      await Promise.all([switching!, returning!]);
    });
    expect(api.openAttachment.mock.lastCall?.[0]).toMatchObject({ session: "first-terminal", resume_from: "1" });
    expect(line(saved.terminal)).toBe("first!");
    expect(api.acknowledgeAttachmentEvent).not.toHaveBeenCalledWith({
      attachment_id: old_attachment,
      event_id: "in-flight",
    });
  });

  it("resets a cached buffer in place when the server requires a checkpoint", async () => {
    const { result } = renderHook(() => useAttachment(renderer));
    await act(async () => { await result.current.connect(first, { terminal_id: first.terminal_id }); });
    await emit(checkpoint(result.current.state.attachment_id!, "old"));
    const saved = visibleTerminal();
    await act(async () => { await result.current.connect(second, { terminal_id: second.terminal_id }); });
    await act(async () => { await result.current.connect(first, { terminal_id: first.terminal_id }); });
    const replacement = checkpoint(result.current.state.attachment_id!, "fresh", "20");
    replacement.history_gap = true;
    replacement.history.truncated = true;
    await emit(replacement);
    expect(line(visibleTerminal().terminal)).toBe("fresh");
    expect(visibleTerminal()).toBe(saved);
    expect(saved.dispose).not.toHaveBeenCalled();
    expect(result.current.state).toMatchObject({ history_gap: false, history_limited: true });
    expect(renderer.resumeSequence()).toBe("20");
  });

  it("keeps host identities separate and releases closed tabs and local restart state", async () => {
    const remote: SessionSummary = { ...first, target: { kind: "ssh", destination: "host" } };
    renderer.activateSession(first);
    await renderer.write(new TextEncoder().encode("local"), "5");
    const local = visibleTerminal();
    renderer.activateSession(remote);
    expect(renderer.resumeSequence()).toBeNull();
    await renderer.write(new TextEncoder().encode("remote"), "6");
    const ssh = visibleTerminal();
    renderer.forgetLocalSessions();
    await Promise.resolve();
    expect(local.dispose).toHaveBeenCalledOnce();
    expect(renderer.resumeSequence()).toBe("6");
    expect(ssh.dispose).not.toHaveBeenCalled();
    renderer.activateSession(first);
    expect(renderer.resumeSequence()).toBeNull();
    renderer.retainSessions(new Set([sessionKey(first)]));
    await Promise.resolve();
    expect(ssh.dispose).toHaveBeenCalledOnce();
    renderer.activateSession(remote);
    expect(renderer.resumeSequence()).toBeNull();
    expect(line(visibleTerminal().terminal)).toBe("");
  });

  it("does not resurrect an invalidated cursor when a pending write finishes", async () => {
    renderer.activateSession(first);
    const pending = renderer.write(new TextEncoder().encode("pending"), "7");
    renderer.invalidateResumeSequence();
    await pending;
    renderer.activateSession(second);
    renderer.activateSession(first);
    expect(line(visibleTerminal().terminal)).toBe("pending");
    expect(renderer.resumeSequence()).toBeNull();
  });
});


describe("durable terminal previews", () => {
  const saved_lines = Array.from({ length: 2300 }, (_, i) => `Codex task ${i + 1}`);

  it("reads only the tail on open, expands the same pane offline on demand and carries that depth into reconnect", async () => {
    const cached = {
      terminal_id: first.terminal_id, checkpoint: checkpoint("saved", "saved prompt", "7").checkpoint,
      history: saved_lines.slice(-64), history_generation: "0", history_gap: false, history_deferred: true,
    };
    api.sessionCache.mockResolvedValueOnce({ kind: "loaded", cache: cached })
      .mockResolvedValueOnce({ kind: "loaded", cache: { ...cached, history: saved_lines, history_deferred: false } });
    api.openAttachment.mockRejectedValueOnce({ code: "backend_error", message: "Offline" });
    const scoped = renderer.sessionRenderer(first);
    renderer.selectSession(first);
    const { result } = renderHook(() => useAttachment(scoped));
    await act(async () => { await result.current.connect(first); });
    expect(scoped.resumeSequence()).toBeNull();
    expect(scoped.pendingHistory?.()).toBeNull();
    const tail = visibleTerminal().terminal;
    expect(tail.buffer.normal.baseY).toBe(64);
    expect(line(tail)).toBe("Codex task 2237");
    expect(api.sessionCache).toHaveBeenCalledOnce();
    tail.scrollToLine(7);
    tail.scrollToLine(5);
    await waitFor(() => expect(visibleTerminal().terminal.buffer.normal.baseY).toBe(2300));
    const expanded = visibleTerminal().terminal;
    expect(expanded.buffer.normal.viewportY).toBe(2241);
    expect(line(expanded, 2241)).toBe("Codex task 2242");
    expect(scoped.resumeSequence()).toBeNull();
    expect(api.sessionCache).toHaveBeenCalledTimes(2);
    expect(api.sessionCache).toHaveBeenLastCalledWith({
      kind: "load", host_key: "local", session_id: first.session_id, terminal_id: first.terminal_id, full_history: true,
    });
    await act(async () => { await result.current.connect(first); });
    expect(api.openAttachment.mock.lastCall?.[0]).toMatchObject({
      history_rows: 2300, resume_from: null, cache_preview: { terminal_id: first.terminal_id, sequence: "7" },
    });
  });

  it("recovers a rotated live window from the styled cache after the transport closes", async () => {
    const open = api.openAttachment.getMockImplementation()!;
    api.openAttachment.mockImplementationOnce(async (...args) => {
      const response = await open(...args);
      return { ...response, attached: { ...response.attached, history_windows: true } };
    });
    const { result } = renderHook(() => useAttachment(renderer));
    await act(async () => { await result.current.connect(first); });
    const id = result.current.state.attachment_id!;
    const initial = withHistoryManifest(checkpoint(id, "prompt"));
    await emit(initial);
    await emit(syncedHistory(initial));
    await waitFor(() => expect(result.current.state.history_loading).toBe(false));
    const text = "\r\n".repeat(423);
    await emit(output(id, 0, text));
    expect(visibleTerminal().terminal.buffer.normal.baseY).toBe(256);
    expect(api.requestAttachmentCheckpoint).not.toHaveBeenCalled();
    const sequence = String(text.length);
    await emit({ event_type: "attachment_exited", attachment_id: id, reason: "session_ended",
      next_sequence: sequence, received_sequence: sequence, exit_code: 0 });
    const rows = [
      { text: "older history", wrapped: false, styles: [{ start: 0, length: 5, style: { bold: true } }] },
      { text: "prompt", wrapped: false }, ...Array.from({ length: 399 }, () => ({ text: "", wrapped: false })),
    ];
    api.sessionCache.mockResolvedValueOnce({ kind: "loaded", cache: {
      terminal_id: first.terminal_id, checkpoint: checkpoint("saved", "\x1b[24;1H", sequence).checkpoint,
      history: [], rows, history_generation: "0", history_gap: false,
    } });
    visibleTerminal().terminal.scrollToLine(0);
    await waitFor(() => expect(visibleTerminal().terminal.buffer.normal.baseY).toBe(401));
    const expanded = visibleTerminal().terminal;
    expect(line(expanded)).toBe("older history");
    expect(expanded.buffer.normal.getLine(0)?.getCell(0)?.isBold()).toBeTruthy();
    expect(expanded.buffer.normal.viewportY).toBe(145);
    expect(api.requestAttachmentCheckpoint).not.toHaveBeenCalled();
  });

  function savedPreview(terminal_id = first.terminal_id, generation: string | null = "0") {
    api.sessionCache.mockResolvedValue({ kind: "loaded", cache: {
      terminal_id, checkpoint: checkpoint("saved", "saved prompt", "7").checkpoint,
      history: saved_lines, history_generation: generation ?? undefined, history_gap: false, history_limited: true,
    } });
  }

  function livePreview(attachment_id: string) {
    const initial = withHistoryManifest(checkpoint(attachment_id, "live prompt", "8"));
    initial.history.lines = saved_lines.slice(-16);
    Object.assign(initial.history_manifest!, { total_rows: "2300", total_lines: "2300", first_line: "2284", truncated: true });
    return initial;
  }

  it("keeps the offline scrollback and reading position from a failed root open through live sync", async () => {
    savedPreview();
    api.openAttachment.mockRejectedValueOnce({ code: "backend_error", message: "Offline" });
    const scoped = renderer.sessionRenderer(first);
    renderer.selectSession(first);
    const { result } = renderHook(() => useAttachment(scoped));
    await act(async () => { await result.current.connect(first); });
    expect(scoped.resumeSequence()).toBeNull();
    await waitFor(() => expect(visibleTerminal().terminal.buffer.normal.baseY).toBe(2300));
    expect(result.current.state).toMatchObject({ history_gap: false, history_limited: true });
    const offline = visibleTerminal().terminal;
    offline.scrollToLine(40);

    await act(async () => { await result.current.connect(first); });
    expect(api.sessionCache).toHaveBeenCalledTimes(1);
    expect(api.openAttachment.mock.lastCall?.[0]).toMatchObject({
      resume_from: null,
      cache_preview: { terminal_id: first.terminal_id, sequence: "7" },
    });
    const initial = livePreview(result.current.state.attachment_id!);
    await emit(initial);
    expect(result.current.state.history_loading).toBe(true);
    expect(visibleTerminal().terminal).toBe(offline);
    expect(offline.buffer.normal.baseY).toBe(2300);
    expect(offline.buffer.normal.viewportY).toBe(40);
    expect(line(offline, 2300)).toBe("live prompt");
    offline.scrollLines(-20);
    await emit({
      ...syncedHistory(initial),
      rows: saved_lines.map((text) => ({ text, wrapped: false })),
    });
    await waitFor(() => expect(result.current.state.history_loading).toBe(false));
    expect(result.current.state).toMatchObject({ history_gap: false, history_limited: true });
    const synced = visibleTerminal().terminal;
    expect(synced.buffer.normal.baseY).toBe(2300);
    expect(synced.buffer.normal.viewportY).toBe(20);
    expect(line(synced, 20)).toBe("Codex task 21");

    // A new unresolved root lookup must not discard the resolved pane or
    // offer its old sequence before the server identifies the pane.
    await act(async () => { await result.current.connect(first); });
    expect(api.openAttachment.mock.lastCall?.[0].resume_from).toBeNull();
    expect(api.openAttachment.mock.lastCall?.[0]).not.toHaveProperty("cache_preview");
    expect(visibleTerminal().terminal).toBe(synced);
    expect(synced.buffer.normal.viewportY).toBe(20);
    expect(api.sessionCache).toHaveBeenCalledTimes(1);
  });

  it("uses the disk cursor only to replace a rewound cache after an offline pane retry", async () => {
    savedPreview();
    api.openAttachment.mockRejectedValueOnce({ code: "session_not_found", message: "Offline" });
    const { result } = renderHook(() => useAttachment(renderer));
    await act(async () => { await result.current.connect(first, { terminal_id: first.terminal_id }); });
    await act(async () => { await result.current.reconnect(); });
    expect(api.sessionCache).toHaveBeenCalledTimes(1);
    expect(api.openAttachment.mock.lastCall?.[0]).toMatchObject({
      session: first.terminal_id, resume_from: null,
      cache_preview: { terminal_id: first.terminal_id, sequence: "7" },
    });
    await emit(checkpoint(result.current.state.attachment_id!, "rewound", "3"));
    expect(line(visibleTerminal().terminal)).toBe("rewound");
    expect(renderer.resumeSequence()).toBe("3");
  });

  it("does not send the offline preview cursor when returning to another retained session", async () => {
    const { result } = renderHook(() => useAttachment(renderer));
    await act(async () => { await result.current.connect(second); });
    await emit(checkpoint(result.current.state.attachment_id!, "other pane", "2"));
    savedPreview();
    api.openAttachment.mockRejectedValueOnce({ code: "session_not_found", message: "Offline" });
    await act(async () => { await result.current.connect(first); });
    await act(async () => { await result.current.connect(second); });
    expect(line(visibleTerminal().terminal)).toBe("other pane");
    expect(api.openAttachment.mock.lastCall?.[0]).not.toHaveProperty("cache_preview");
  });

  it("hydrates the rest of a disk preview if live output arrives before the saved rows finish", async () => {
    savedPreview();
    const { result } = renderHook(() => useAttachment(renderer));
    await act(async () => { await result.current.connect(first); });
    const initial = livePreview(result.current.state.attachment_id!);
    await emit(initial);
    await emit(output(initial.attachment_id, 8, "!"));
    await waitFor(() => expect(visibleTerminal().terminal.buffer.normal.baseY).toBe(2300));
    expect(result.current.state.history_loading).toBe(true);
    expect(line(visibleTerminal().terminal, 2300)).toBe("live prompt!");
    const verified = ["verified row", ...saved_lines.slice(1)];
    await emit({
      ...syncedHistory(initial),
      rows: verified.map((text) => ({ text, wrapped: false })),
    });
    await waitFor(() => expect(result.current.state.history_loading).toBe(false));
    expect(line(visibleTerminal().terminal)).toBe("verified row");
    expect(line(visibleTerminal().terminal, 2300)).toBe("live prompt!");
  });

  it("drops a saved root immediately when the server resolves another pane with the same generation", async () => {
    savedPreview("previous-pane");
    const { result } = renderHook(() => useAttachment(renderer));
    await act(async () => { await result.current.connect(first); });
    expect(visibleTerminal().terminal.buffer.normal.baseY).toBe(0);
    await emit(livePreview(result.current.state.attachment_id!));
    expect(visibleTerminal().terminal.buffer.normal.baseY).toBe(16);
    expect(line(visibleTerminal().terminal)).toBe(saved_lines[saved_lines.length - 16]);
  });

  it.each(["9", null])("replaces an incompatible disk generation (%s) even with the same pane ID", async (generation) => {
    savedPreview(first.terminal_id, generation);
    const { result } = renderHook(() => useAttachment(renderer));
    await act(async () => { await result.current.connect(first); });
    await emit(livePreview(result.current.state.attachment_id!));
    expect(visibleTerminal().terminal.buffer.normal.baseY).toBe(16);
    expect(line(visibleTerminal().terminal)).toBe(saved_lines[saved_lines.length - 16]);
  });

  it("keeps an incomplete disk preview quiet while a fresh live checkpoint is pending", async () => {
    const store = new NotificationStore();
    api.sessionCache.mockResolvedValue({ kind: "loaded", cache: {
      terminal_id: first.terminal_id, checkpoint: checkpoint("saved", "saved preview", "7").checkpoint,
      history: [], history_gap: true,
    } });
    const original_open = api.openAttachment.getMockImplementation()!;
    let finish!: () => Promise<void>;
    api.openAttachment.mockImplementationOnce((request: OpenAttachmentRequest, on_event: (event: AttachmentEvent) => void) =>
      new Promise((resolve) => { finish = async () => resolve(await original_open(request, on_event)); }));
    const { result } = renderHook(() => {
      const attachment = useAttachment(renderer);
      useAttachmentNotifications(attachment);
      return attachment;
    }, { wrapper: ({ children }: { children: ReactNode }) => <NotificationProvider store={store}>{children}</NotificationProvider> });
    let connecting!: Promise<void>;
    await act(async () => { connecting = result.current.connect(first); });
    await waitFor(() => expect(result.current.state.has_applied_content).toBe(true));
    expect(renderer.resumeSequence()).toBeNull();
    expect(result.current.state.reconnect_sequence).toBeNull();
    expect(api.openAttachment.mock.lastCall?.[0]).toMatchObject({
      resume_from: null,
      cache_preview: { terminal_id: first.terminal_id, sequence: "7" },
    });
    expect(result.current.state).toMatchObject({ history_loading: true, history_gap: true });
    expect(store.snapshot().entries.some((entry) => entry.title === "Earlier output unavailable")).toBe(false);
    await act(async () => { await finish(); await connecting; });
    expect(result.current.state).toMatchObject({ phase: "attached", history_loading: true });
    expect(store.snapshot().entries.some((entry) => entry.title === "Earlier output unavailable")).toBe(false);
    await emit(checkpoint(result.current.state.attachment_id!, "authoritative", "3"));
    expect(renderer.resumeSequence()).toBe("3");
    expect(result.current.state).toMatchObject({ has_applied_content: true, history_loading: false, history_gap: false });
    expect(store.snapshot().entries.some((entry) => entry.title === "Earlier output unavailable")).toBe(false);
  });

  it("keeps the retained screen through failed retries instead of repainting an older disk preview", async () => {
    const { result } = renderHook(() => useAttachment(renderer));
    await act(async () => { await result.current.connect(first); });
    await emit(checkpoint(result.current.state.attachment_id!, "retained live screen", "10"));
    const visible = visibleTerminal();
    const restore = vi.spyOn(renderer, "restoreCheckpoint");
    api.sessionCache.mockClear().mockResolvedValue({ kind: "loaded", cache: {
      terminal_id: first.terminal_id, checkpoint: checkpoint("saved", "older disk preview", "5").checkpoint,
      history: [], history_gap: false,
    } });
    const failure = { code: "backend_error", message: "Temporary transport failure" };
    api.sendInput.mockRejectedValueOnce(failure);
    api.openAttachment.mockRejectedValueOnce(failure);
    vi.useFakeTimers();
    await act(async () => { result.current.handleInput(new TextEncoder().encode("x")); });
    expect(renderer.resumeSequence()).toBeNull();
    expect(result.current.state.phase).toBe("retry_wait");
    await act(async () => { await vi.advanceTimersByTimeAsync(250); });
    expect(api.sessionCache).not.toHaveBeenCalled();
    expect(result.current.state.phase).toBe("retry_wait");
    expect(visibleTerminal()).toBe(visible);
    expect(line(visible.terminal)).toBe("retained live screen");
    await act(async () => { await vi.advanceTimersByTimeAsync(500); });
    expect(result.current.state.phase).toBe("attached");
    expect(api.openAttachment).toHaveBeenCalledTimes(3);
    expect(api.openAttachment.mock.lastCall?.[0].resume_from).toBeNull();
    expect(api.sessionCache).not.toHaveBeenCalled();
    expect(restore).not.toHaveBeenCalled();
    expect(visibleTerminal()).toBe(visible);
    expect(line(visible.terminal)).toBe("retained live screen");
    vi.useRealTimers();
    await emit(checkpoint(result.current.state.attachment_id!, "authoritative replacement", "20"));
    expect(restore).toHaveBeenCalledOnce();
    expect(line(visible.terminal)).toBe("authoritative replacement");
    expect(renderer.resumeSequence()).toBe("20");
  });

  it("retains a root preview while adopting its resolved terminal before the live checkpoint", async () => {
    api.sessionCache.mockResolvedValue({ kind: "loaded", cache: {
      terminal_id: first.terminal_id, checkpoint: checkpoint("saved", "saved preview", "7").checkpoint,
      history: [], history_gap: false,
    } });
    const { result } = renderHook(() => useAttachment(renderer));
    await act(async () => { await result.current.connect(first); });
    expect(line(visibleTerminal().terminal)).toBe("saved preview");
    expect(api.openAttachment.mock.lastCall?.[0].resume_from).toBeNull();
    await emit(checkpoint(result.current.state.attachment_id!, "authoritative screen", "9"));
    expect(line(visibleTerminal().terminal)).toBe("authoritative screen");
  });

  it("shows the saved screen when the daemon is offline without using it as an unsafe replay cursor", async () => {
    api.sessionCache.mockResolvedValue({ kind: "loaded", cache: {
      terminal_id: first.terminal_id, checkpoint: checkpoint("saved", "saved current", "7").checkpoint,
      history: [], history_gap: false,
    } });
    api.openAttachment.mockRejectedValue({ code: "session_not_found", message: "Session no longer exists" });
    const { result } = renderHook(() => useAttachment(renderer));
    await act(async () => { await result.current.connect(first); });
    expect(line(visibleTerminal().terminal)).toBe("saved current");
    expect(renderer.resumeSequence()).toBeNull();
    expect(result.current.state.has_applied_content).toBe(true);
    expect(result.current.has_cached_content).toBe(true);
    expect(result.current.state.phase).toBe("error");
    expect(api.openAttachment).toHaveBeenCalledWith(expect.objectContaining({ resume_from: null }), expect.any(Function), expect.any(AbortSignal), expect.any(Function));
  });

  it("reports a disk-cache failure before opening a live channel", async () => {
    api.sessionCache.mockRejectedValue(new Error("Local cache is unreadable"));
    const { result } = renderHook(() => useAttachment(renderer));
    await act(async () => { await result.current.connect(first); });
    expect(result.current.state.error_code).toBe("local_cache_failed");
    expect(result.current.state.message).toBe("Local cache is unreadable");
    expect(api.openAttachment).not.toHaveBeenCalled();
  });
});

describe("opened session channels", () => {
  it("writes and acknowledges output in both tabs without rerendering the workspace", async () => {
    let attachments!: ReturnType<typeof useSessionAttachments>;
    const renderWorkspace = vi.fn();
    function Workspace() {
      renderWorkspace();
      attachments = useSessionAttachments(renderer);
      return <>{attachments.controllers}</>;
    }
    render(<Workspace />);
    act(() => { void attachments.connect(first); });
    await waitFor(() => expect(attachments.state.phase).toBe("attached"));
    act(() => { void attachments.restoreBackground(second, {}); });
    await waitFor(() => expect(attachments.states[1]?.phase).toBe("attached"));
    const foreground = attachments.state.attachment_id!;
    const background = attachments.states[1].attachment_id!;
    await emit(output(foreground, 0, "A"));
    await emit(output(background, 0, "B"));
    renderWorkspace.mockClear();
    api.acknowledgeAttachmentEvent.mockClear();

    // Flush each frame separately so React cannot batch the burst into one update.
    for (let sequence = 1; sequence <= 3; sequence++) {
      await emit(output(foreground, sequence, "x"));
      await emit(output(background, sequence, "y"));
    }
    expect(api.acknowledgeAttachmentEvent).toHaveBeenCalledTimes(6);
    expect(renderWorkspace).not.toHaveBeenCalled();
    expect(line(visibleTerminal().terminal)).toBe("Axxx");
    act(() => { attachments.selectExisting(sessionKey(second)); });
    expect(line(visibleTerminal().terminal)).toBe("Byyy");
  });

  describe("restoring background tabs", () => {
    let attachments: ReturnType<typeof useSessionAttachments>;

    beforeEach(() => {
      function TestComponent() {
        attachments = useSessionAttachments(renderer);
        return <><button type="button" role="tab">Workspace</button>{attachments.controllers}</>;
      }
      render(<TestComponent />);
    });

    it("keeps selection and focus while recovering a fixed-size tab and its free leases", async () => {
      act(() => { void attachments.connect(first, { resize_with_window: false }); });
      await waitFor(() => expect(attachments.state.phase).toBe("attached"));
      const active = visibleTerminal();
      const selected = vi.spyOn(renderer, "selectSession");
      const focus = vi.spyOn(renderer, "focus");
      const tab = screen.getByRole("tab");
      tab.focus();
      const restore = attachments.restoreBackground;
      act(() => {
        void restore(second, { resize_with_window: false, resize_control: true, focus_on_connect: true });
        void restore(second, { resize_with_window: true });
      });
      await waitFor(() => expect(attachments.states[1]?.phase).toBe("attached"));
      const background = attachments.states[1];
      expect(attachments.restoreBackground).toBe(restore);
      expect(api.openAttachment.mock.lastCall?.[0]).toMatchObject({
        session: second.session_id, request_input_lease: true, request_layout_lease: false,
      });
      await waitFor(() => expect(api.acquireAttachmentLease).toHaveBeenCalledExactlyOnceWith({
        attachment_id: background.attachment_id, lease: "layout",
      }));
      await emit(checkpoint(background.attachment_id!, "background output"));
      await act(async () => restore(first, { terminal_id: sibling.terminal_id }));
      expect(attachments.selected_session_key).toBe(sessionKey(first));
      expect(attachments.state.session).toMatchObject(first);
      expect(visibleTerminal() === active).toBe(true);
      expect(document.activeElement).toBe(tab);
      expect(selected).not.toHaveBeenCalled();
      expect(focus).not.toHaveBeenCalled();
      expect(api.detachAttachment).not.toHaveBeenCalled();
      act(() => { attachments.selectExisting(sessionKey(second)); });
      expect(line(visibleTerminal().terminal)).toBe("background output");
      expect(api.openAttachment).toHaveBeenCalledTimes(2);
    });

    it("keeps a background attachment read-only when another client owns both leases", async () => {
      const open = api.openAttachment.getMockImplementation()!;
      const held = { held: true, owned_by_client: false };
      api.openAttachment.mockImplementationOnce(async (...args) => {
        const response = await open(...args);
        response.attached.input_lease = held;
        response.attached.layout_lease = held;
        return response;
      });
      act(() => { void attachments.restoreBackground(first, { resize_with_window: true }); });
      await waitFor(() => expect(attachments.states[0]).toMatchObject({
        phase: "attached", input_lease: held, layout_lease: held, resize_with_window: false,
      }));
      expect(attachments.selected_session_key).toBeNull();
      expect(api.acquireAttachmentLease).not.toHaveBeenCalled();
      expect(api.releaseAttachmentLease).not.toHaveBeenCalled();
      expect(api.resizeAttachment).not.toHaveBeenCalled();
    });

    it("rejects a different session resolved by name without selecting it", async () => {
      const open = api.openAttachment.getMockImplementation()!;
      api.openAttachment.mockImplementationOnce(async (...args) => {
        const response = await open(...args);
        response.attached.session = second;
        return response;
      });
      act(() => { void attachments.restoreBackground(first, { exact_session_id: false }); });
      await waitFor(() => expect(attachments.states[0]?.error_code).toBe("session_not_found"));
      expect(api.detachAttachment).toHaveBeenCalledExactlyOnceWith({ attachment_id: "attachment-0" });
      expect(attachments.selected_session_key).toBeNull();
    });

    it.each(["close", "reset", "forget"])("settles a pending restore on %s before its controller mounts", async (action) => {
      await act(async () => {
        const pending = attachments.restoreBackground(second, {});
        if (action === "close") await attachments.closeSession(second);
        else if (action === "reset") attachments.resetAfterDaemonRestart();
        else attachments.forgetRestartedSessions(new Set([sessionKey(second)]));
        await pending;
      });
      expect(attachments.session_keys.size).toBe(0);
      expect(api.openAttachment).not.toHaveBeenCalled();
    });
  });

  describe("replacing the primary pane", () => {
    let attachments: ReturnType<typeof useSessionAttachments>;
    let unmount: () => void;

    beforeEach(async () => {
      const open = api.openAttachment.getMockImplementation()!;
      api.openAttachment.mockImplementation(async (...args) => {
        const response = await open(...args);
        if (args[0].session === sibling.terminal_id) response.attached.session = sibling;
        return response;
      });
      function TestComponent() {
        attachments = useSessionAttachments(renderer);
        return <><button type="button" role="tab">Workspace</button>{attachments.controllers}</>;
      }
      unmount = render(<TestComponent />).unmount;
      act(() => { void attachments.connect(first, { resize_with_window: false }); });
      await waitFor(() => expect(attachments.state.phase).toBe("attached"));
    });

    it.each([true, false])("rebinds the original tab after the moved pane reports its new owner (focus=%s)", async (focus) => {
      const replace = attachments.replacePrimary;
      const attachment_id = attachments.state.attachment_id!;
      await emit({ event_type: "view_changed", attachment_id, view: {
        session_id: "moved", session_name: "Moved", view_id: "moved-view", revision: "0",
        canvas_size: size, zoomed_terminal_id: null, panes: [], terminals: [],
        layout: { kind: "terminal", terminal_id: first.terminal_id! },
      } });
      expect(attachments.state.session?.session_id).toBe("moved");
      const tab = screen.getByRole("tab");
      tab.focus();
      await act(async () => replace(sibling, focus));
      expect(api.detachAttachment).toHaveBeenCalledExactlyOnceWith({ attachment_id });
      expect(api.openAttachment.mock.lastCall?.[0].session).toBe(sibling.terminal_id);
      expect(attachments.selected_session_key).toBe(sessionKey(first));
      expect(attachments.state).toMatchObject({ phase: "attached", session: sibling, resize_with_window: true });
      expect(document.activeElement).toBe(focus ? visibleTerminal().container.querySelector("textarea") : tab);
    });

    it("transfers an exited primary after its attachment has closed", async () => {
      const attachment_id = attachments.state.attachment_id!;
      await emit({ event_type: "session_ended", attachment_id, session_id: first.session_id, exit_code: 0 });
      await emit({ event_type: "attachment_exited", attachment_id, reason: "session_ended", exit_code: 0,
        next_sequence: "0", received_sequence: "0" });
      expect(attachments.state).toMatchObject({ phase: "ended", attachment_id: null });
      await act(async () => attachments.replacePrimary(sibling));
      expect(attachments.state).toMatchObject({ phase: "attached", session: sibling });
      expect(document.activeElement).toBe(visibleTerminal().container.querySelector("textarea"));
    });

    it("rebinds a background tab without selecting it or moving keyboard focus", async () => {
      const replace = attachments.replacePrimary;
      act(() => { void attachments.connect(second); });
      await waitFor(() => expect(attachments.state).toMatchObject({ phase: "attached", session: second }));
      const foreground = visibleTerminal();
      const selected = vi.spyOn(renderer, "selectSession");
      const focus = vi.spyOn(renderer, "focus");
      const tab = screen.getByRole("tab");
      tab.focus();
      await act(async () => replace(sibling));
      const survivor = attachments.states.find((state) => state.session?.terminal_id === sibling.terminal_id)!;
      expect(survivor.phase).toBe("attached");
      await emit(checkpoint(survivor.attachment_id!, "surviving shell"));
      expect(attachments.selected_session_key).toBe(sessionKey(second));
      expect(attachments.state.session).toMatchObject(second);
      expect(selected).not.toHaveBeenCalled();
      expect(focus).not.toHaveBeenCalled();
      expect(visibleTerminal() === foreground).toBe(true);
      expect(document.activeElement).toBe(tab);

      await act(async () => attachments.connect(first, { terminal_id: sibling.terminal_id }));
      expect(api.openAttachment).toHaveBeenCalledTimes(3);
      expect(line(visibleTerminal().terminal)).toBe("surviving shell");
    });

    it.each(["unmount", "close", "reopen", "replace", "reconnect", "automatic recovery"])("ignores a stale handoff after %s", async (change) => {
      const replace = attachments.replacePrimary;
      if (change === "unmount") unmount();
      if (change === "close" || change === "reopen") await act(async () => attachments.closeSession(first));
      if (change === "reopen") {
        act(() => { void attachments.connect(first); });
        await waitFor(() => expect(attachments.state.phase).toBe("attached"));
      }
      if (change === "replace") await act(async () => attachments.replacePrimary(sibling));
      if (change === "reconnect") await act(async () => attachments.reconnect());
      if (change === "automatic recovery") {
        await emit({ event_type: "attachment_exited", attachment_id: attachments.state.attachment_id!,
          reason: "connection_closed", exit_code: null, next_sequence: "0", received_sequence: "0" });
        await waitFor(() => expect(attachments.state).toMatchObject({ phase: "attached", attachment_id: "attachment-1" }));
      }
      const current = attachments.state.attachment_id;
      api.openAttachment.mockClear();
      api.detachAttachment.mockClear();
      await act(async () => replace(sibling));
      expect(api.openAttachment).not.toHaveBeenCalled();
      expect(api.detachAttachment).not.toHaveBeenCalled();
      expect(attachments.state.attachment_id).toBe(current);
    });

    it("rejects an old handoff while reconnect is still detaching the original stream", async () => {
      const replace = attachments.replacePrimary;
      const attachment_id = attachments.state.attachment_id;
      let finish!: () => void;
      api.detachAttachment.mockReturnValueOnce(new Promise<void>((resolve) => { finish = resolve; }));
      let reconnecting!: Promise<void>;
      await act(async () => { reconnecting = attachments.reconnect(); });
      expect(attachments.state.attachment_id).toBe(attachment_id);
      await act(async () => replace(sibling));
      await act(async () => { finish(); await reconnecting; });
      expect(api.openAttachment).toHaveBeenCalledTimes(2);
      expect(attachments.state).toMatchObject({ phase: "attached", session: first });
    });
  });

  it("does not redirect an input action when another tab becomes active", async () => {
    let attachments!: ReturnType<typeof useSessionAttachments>;
    function TestComponent() {
      attachments = useSessionAttachments(renderer);
      return <>{attachments.controllers}</>;
    }
    render(<TestComponent />);
    act(() => { void attachments.connect(first); });
    await waitFor(() => expect(attachments.state.phase).toBe("attached"));
    const release = attachments.toggleInputLease;
    act(() => { void attachments.connect(second); });
    await waitFor(() => expect(attachments.state).toMatchObject({ phase: "attached", session: { session_id: second.session_id } }));
    await act(async () => { await release(); });
    expect(api.releaseAttachmentLease).not.toHaveBeenCalled();
    await act(async () => { await attachments.toggleInputLease(); });
    expect(api.releaseAttachmentLease).toHaveBeenCalledExactlyOnceWith({ attachment_id: attachments.state.attachment_id, lease: "input" });
  });

  it.each([
    ["exit", "unmount"], ["exit", "connection loss"], ["missing", "unmount"], ["missing", "connection loss"],
  ] as const)("tracks the last split when the primary reports %s in the background (%s)", async (cause, change) => {
    let attachments!: ReturnType<typeof useSessionAttachments>;
    function TestComponent() {
      attachments = useSessionAttachments(renderer);
      return <>{attachments.controllers}</>;
    }
    render(<TestComponent />);
    act(() => { void attachments.connect(first); });
    await waitFor(() => expect(attachments.state.phase).toBe("attached"));
    const attachment_id = attachments.state.attachment_id!;
    const firstState = () => attachments.states.find((state) => state.session?.session_id === first.session_id);

    const split_renderer = new XtermRenderer(document.createElement("div"), () => undefined, size);
    pane_renderers.push(split_renderer);
    const split = renderHook(() => useAttachment(split_renderer, false));
    const open = api.openAttachment.getMockImplementation()!;
    api.openAttachment.mockImplementationOnce(async (...args) => {
      const response = await open(...args);
      response.attached.session = sibling;
      return response;
    });
    await act(async () => { await split.result.current.connect(sibling, { terminal_id: sibling.terminal_id, resize_with_window: false }); });
    expect(split.result.current.state.phase).toBe("attached");
    if (cause === "missing") {
      await emit({ event_type: "attachment_error", attachment_id, code: "session_not_found", message: "Missing" });
    } else {
      await emit({ event_type: "session_ended", attachment_id, session_id: first.session_id, exit_code: 7 });
      await emit({ event_type: "attachment_exited", attachment_id, reason: "session_ended", exit_code: 7,
        next_sequence: "0", received_sequence: "0" });
    }
    const retained = cause === "missing" ? { phase: "error", error_code: "session_not_found" }
      : { phase: "ended", message: { id: "attachment.exit_code", values: { code: 7 } } };
    const live = { phase: "attached", message: null, error_code: null };
    expect(attachments.state).toMatchObject(retained);
    expect(attachments.session_state).toMatchObject(live);
    expect(firstState()).toMatchObject(live);

    act(() => { void attachments.connect(second); });
    await waitFor(() => expect(attachments.state).toMatchObject({ phase: "attached", session: { session_id: second.session_id } }));
    expect(firstState()).toMatchObject(live);
    // Clicking the tab or sidebar row uses connect even when another split
    // is still attached. Do not replace the retained primary on the way back.
    const opens = api.openAttachment.mock.calls.length;
    const sibling_id = split.result.current.state.attachment_id;
    await act(async () => { await attachments.connect(first, { focus_on_connect: false, exact_session_id: true }); });
    expect(attachments.state).toMatchObject(retained);
    expect(attachments.session_state).toMatchObject(live);
    expect(split.result.current.state.attachment_id).toBe(sibling_id);
    expect(api.openAttachment).toHaveBeenCalledTimes(opens);
    act(() => { attachments.selectExisting(sessionKey(second)); });
    if (change === "connection loss") {
      await emit({ event_type: "attachment_exited", attachment_id: split.result.current.state.attachment_id!,
        reason: "connection_closed", exit_code: null, next_sequence: null, received_sequence: "0" });
      expect(firstState()).toMatchObject({ phase: "reconnecting", message: null, error_code: null });
      expect(attachments.session_state.session?.session_id).toBe(second.session_id);
    }
    split.unmount();
    await waitFor(() => expect(firstState()).toMatchObject(retained));
    expect(attachments.session_state).toMatchObject({ phase: "attached", session: { session_id: second.session_id } });
    act(() => { attachments.selectExisting(sessionKey(first)); });
    expect(attachments.session_state).toMatchObject(retained);
    expect(attachments.state).toMatchObject(retained);
  });

  it("waits for the first attachment before moving focus from the previous session", async () => {
    let attachments!: ReturnType<typeof useSessionAttachments>;
    function TestComponent() {
      attachments = useSessionAttachments(renderer);
      return <><button type="button" role="tab">New session</button>{attachments.controllers}</>;
    }
    render(<TestComponent />);
    const tab = screen.getByRole("tab");
    tab.focus();
    const focus = vi.spyOn(renderer, "focus");
    act(() => { void attachments.connect(first); });
    expect(focus).not.toHaveBeenCalled();
    expect(document.activeElement).toBe(tab);
    await waitFor(() => expect(attachments.state.phase).toBe("attached"));
    expect(focus).toHaveBeenCalledOnce();
    expect(document.activeElement).toBe(visibleTerminal().container.querySelector("textarea"));
  });

  it("leaves focus on the tab during a background open and restores normal focus for explicit activation", async () => {
    let attachments!: ReturnType<typeof useSessionAttachments>;
    function TestComponent() {
      attachments = useSessionAttachments(renderer);
      return <><button type="button" role="tab">Task</button>{attachments.controllers}</>;
    }
    render(<TestComponent />);
    const tab = screen.getByRole("tab");
    tab.focus();
    const focus = vi.spyOn(renderer, "focus");
    act(() => { void attachments.connect(first, { focus_on_connect: false }); });
    expect(document.activeElement).toBe(tab);
    await waitFor(() => expect(attachments.state.phase).toBe("attached"));
    expect(document.activeElement).toBe(tab);
    expect(focus).not.toHaveBeenCalled();
    expect(api.openAttachment.mock.lastCall?.[0]).not.toHaveProperty("focus_on_connect");

    // Opening a specific pane reuses the same entry and merges its options.
    await act(async () => { await attachments.connect(first, { terminal_id: first.terminal_id }); });
    expect(api.openAttachment).toHaveBeenCalledTimes(2);
    expect(focus).toHaveBeenCalledTimes(2);
    expect(document.activeElement).toBe(visibleTerminal().container.querySelector("textarea"));
  });

  it("leaves a missing SSH tab offline on selection but honors a changed route and explicit reconnect", async () => {
    const remote: SessionSummary = { ...first, target: { kind: "ssh", host_id: "fixture", destination: "direct" } };
    const backup: SessionSummary = { ...first, target: { kind: "ssh", host_id: "fixture", destination: "backup" } };
    const open = api.openAttachment.getMockImplementation()!;
    api.openAttachment.mockImplementation(async (...args) => {
      const response = await open(...args);
      response.attached.session = { ...first, target: args[0].target };
      return response;
    });
    let attachments!: ReturnType<typeof useSessionAttachments>;
    function TestComponent() {
      attachments = useSessionAttachments(renderer);
      return <>{attachments.controllers}</>;
    }
    render(<TestComponent />);
    act(() => { void attachments.connect(remote); });
    await waitFor(() => expect(attachments.state.phase).toBe("attached"));
    const missing = () => emit({ event_type: "attachment_error", attachment_id: attachments.state.attachment_id!,
      code: "session_not_found", message: "Missing" });
    await missing();
    await act(async () => { await attachments.connect(remote); });
    expect(api.openAttachment).toHaveBeenCalledOnce();
    expect(attachments.state.error_code).toBe("session_not_found");
    await act(async () => { await attachments.connect(backup); });
    expect(api.openAttachment).toHaveBeenCalledTimes(2);
    expect(attachments.state).toMatchObject({ phase: "attached", session: backup });
    await missing();
    await act(async () => { await attachments.reconnect(); });
    expect(api.openAttachment).toHaveBeenCalledTimes(3);
    expect(attachments.state).toMatchObject({ phase: "attached", session: backup });
  });

  it("preserves tab focus when browsing an existing channel that needs a retry", async () => {
    let attachments!: ReturnType<typeof useSessionAttachments>;
    function TestComponent() {
      attachments = useSessionAttachments(renderer);
      return <><button type="button" role="tab">Task</button>{attachments.controllers}</>;
    }
    render(<TestComponent />);
    act(() => { void attachments.connect(first); });
    await waitFor(() => expect(attachments.state.phase).toBe("attached"));
    const attachment_id = attachments.state.attachment_id!;
    await emit({ event_type: "attachment_error", attachment_id, code: "invalid_request", message: "Stopped" });
    const tab = screen.getByRole("tab");
    tab.focus();
    await act(async () => { await attachments.connect(first, { focus_on_connect: false }); });
    expect(attachments.state.phase).toBe("attached");
    expect(api.openAttachment).toHaveBeenCalledTimes(2);
    expect(document.activeElement).toBe(tab);
  });

  it("does not reclaim focus after a selected tab finishes reconnecting", async () => {
    let attachments!: ReturnType<typeof useSessionAttachments>;
    function TestComponent() {
      attachments = useSessionAttachments(renderer);
      return <>{attachments.controllers}</>;
    }
    render(<TestComponent />);
    act(() => { void attachments.connect(first); });
    await waitFor(() => expect(attachments.state.phase).toBe("attached"));
    const attachment_id = attachments.state.attachment_id!;
    await emit(checkpoint(attachment_id, "cached screen"));
    await emit({ event_type: "attachment_error", attachment_id, code: "invalid_request", message: "Stopped" });
    const original_open = api.openAttachment.getMockImplementation()!;
    let finish!: () => Promise<void>;
    api.openAttachment.mockImplementationOnce((request: OpenAttachmentRequest, on_event: (event: AttachmentEvent) => void) =>
      new Promise((resolve) => { finish = async () => resolve(await original_open(request, on_event)); }));
    let connecting!: Promise<void>;
    await act(async () => { connecting = attachments.connect(first); });
    expect(attachments.state.phase).toBe("reconnecting");
    const control = document.createElement("input");
    document.body.append(control);
    control.focus();
    await act(async () => { await finish(); await connecting; });
    expect(attachments.state.phase).toBe("attached");
    expect(document.activeElement).toBe(control);
    control.remove();
  });

  it("keeps the selected scoped tab visible when its cache disappears during reconnect", async () => {
    let attachments!: ReturnType<typeof useSessionAttachments>;
    function TestComponent() {
      attachments = useSessionAttachments(renderer);
      return <>{attachments.controllers}</>;
    }
    render(<TestComponent />);
    act(() => { void attachments.connect(first); });
    await waitFor(() => expect(attachments.state.phase).toBe("attached"));
    await emit(checkpoint("attachment-0", "old screen", "5"));
    const previous = visibleTerminal();
    const open = api.openAttachment.getMockImplementation()!;
    api.openAttachment.mockImplementationOnce(async (...args) => {
      const response = await open(...args);
      renderer.retainSessions(new Set());
      return response;
    });
    await emit({ event_type: "attachment_exited", attachment_id: "attachment-0", reason: "connection_closed", exit_code: null, next_sequence: "5", received_sequence: "5" });
    await waitFor(() => expect(api.openAttachment).toHaveBeenCalledTimes(3));
    await waitFor(() => expect(attachments.state.phase).toBe("attached"));
    expect(api.openAttachment.mock.lastCall?.[0].resume_from).toBeNull();
    await emit(checkpoint("attachment-2", "restored selected screen", "9"));
    expect(line(visibleTerminal().terminal)).toBe("restored selected screen");
    expect(previous.dispose).toHaveBeenCalledOnce();
    expect(renderer.resumeSequence()).toBe("9");
  });

  it("keeps a moved background pane's live cache in its opened tab across tab switches and retention", async () => {
    let attachments!: ReturnType<typeof useSessionAttachments>;
    function TestComponent() {
      attachments = useSessionAttachments(renderer);
      return <>{attachments.controllers}</>;
    }
    render(<TestComponent />);
    act(() => { void attachments.connect(first); });
    await waitFor(() => expect(attachments.state.phase).toBe("attached"));
    await emit(checkpoint("attachment-0", "first screen", "5"));
    const original = visibleTerminal();
    act(() => { void attachments.connect(second); });
    await waitFor(() => expect(attachments.state.session?.session_id).toBe(second.session_id));
    await waitFor(() => expect(attachments.state.phase).toBe("attached"));
    await emit(checkpoint("attachment-1", "second screen", "8"));
    const foreground = visibleTerminal();
    const open = api.openAttachment.getMockImplementation()!;
    api.openAttachment.mockImplementation(async (...args) => {
      const response = await open(...args);
      if (args[0].session === first.terminal_id) response.attached.session = { ...first, session_id: "promoted", view_id: "promoted-view" };
      return response;
    });

    await emit({ event_type: "attachment_exited", attachment_id: "attachment-0", reason: "connection_closed", exit_code: null, next_sequence: "5", received_sequence: "5" });
    await waitFor(() => expect(attachments.states.find((state) => state.session?.session_id === "promoted")?.phase).toBe("attached"));
    expect(api.openAttachment.mock.lastCall?.[0].resume_from).toBe("5");
    expect(visibleTerminal() === foreground).toBe(true);
    await emit(output("attachment-2", 5, " moved"));
    const open_keys = new Set([sessionKey(first), sessionKey(second)]);
    act(() => { attachments.retainSessions(open_keys); renderer.retainSessions(open_keys); });
    await act(async () => { await attachments.connect(first); });
    expect(visibleTerminal() === original).toBe(true);
    expect(line(original.terminal)).toBe("first screen moved");
    await act(async () => { await attachments.connect(second); await attachments.connect(first); });
    await emit(output("attachment-2", 11, " live"));
    expect(line(visibleTerminal().terminal)).toBe("first screen moved live");
    expect(renderer.resumeSequence()).toBe("16");
    expect(original.dispose).not.toHaveBeenCalled();
    expect(line(foreground.terminal)).toBe("second screen");
    expect(api.openAttachment).toHaveBeenCalledTimes(3);
  });

  it("reconnects a background root stream without clearing its screen or changing the visible tab", async () => {
    let attachments!: ReturnType<typeof useSessionAttachments>;
    function TestComponent() {
      attachments = useSessionAttachments(renderer);
      return <>{attachments.controllers}</>;
    }
    render(<TestComponent />);
    act(() => { void attachments.connect(first); });
    await waitFor(() => expect(attachments.state.phase).toBe("attached"));
    await emit(checkpoint("attachment-0", "first screen", "5"));
    const background = visibleTerminal();
    act(() => { void attachments.connect(second); });
    await waitFor(() => expect(attachments.state.session?.session_id).toBe(second.session_id));
    await waitFor(() => expect(attachments.state.phase).toBe("attached"));
    await emit(checkpoint("attachment-1", "visible second", "8"));
    const foreground = visibleTerminal();

    await emit({ event_type: "attachment_exited", attachment_id: "attachment-0", reason: "connection_closed", exit_code: null, next_sequence: "5", received_sequence: "5" });
    await waitFor(() => expect(api.openAttachment).toHaveBeenCalledTimes(3));
    await waitFor(() => expect(attachments.states.find((state) => state.session?.session_id === first.session_id)?.phase).toBe("attached"));
    expect(api.openAttachment.mock.lastCall?.[0]).toMatchObject({ session: first.terminal_id, resume_from: "5" });
    expect(visibleTerminal()).toBe(foreground);
    expect(api.setAttachmentDeliveryMode).toHaveBeenCalledWith({ attachment_id: "attachment-2", mode: "state" });
    await emit(output("attachment-2", 5, " new output"));
    expect(line(foreground.terminal)).toBe("visible second");
    await act(async () => { await attachments.connect(first); });
    expect(visibleTerminal() === background).toBe(true);
    expect(api.setAttachmentDeliveryMode).toHaveBeenCalledWith({ attachment_id: "attachment-2", mode: "stream" });
    expect(line(background.terminal)).toBe("first screen new output");
    expect(background.dispose).not.toHaveBeenCalled();
  });

  it("keeps receiving background output and switches without reopening either channel", async () => {
    let attachments!: ReturnType<typeof useSessionAttachments>;
    function TestComponent() {
      attachments = useSessionAttachments(renderer);
      return <>{attachments.controllers}</>;
    }
    render(<TestComponent />);
    act(() => { void attachments.connect(first); });
    await waitFor(() => expect(attachments.state.phase).toBe("attached"));
    await emit(checkpoint("attachment-0", "first"));
    expect(api.setAttachmentDeliveryMode).not.toHaveBeenCalled();
    act(() => { void attachments.connect(second); });
    await waitFor(() => expect(attachments.state.session?.session_id).toBe("second"));
    await waitFor(() => expect(attachments.state.phase).toBe("attached"));
    await emit(checkpoint("attachment-1", "second"));
    expect(api.setAttachmentDeliveryMode).toHaveBeenCalledExactlyOnceWith({ attachment_id: "attachment-0", mode: "state" });
    await emit(output("attachment-0", 0, " background"));
    expect(line(visibleTerminal().terminal)).toBe("second");
    await act(async () => { await attachments.connect(first); });
    expect(line(visibleTerminal().terminal)).toBe("first background");
    expect(api.setAttachmentDeliveryMode).toHaveBeenCalledWith({ attachment_id: "attachment-0", mode: "stream" });
    expect(api.setAttachmentDeliveryMode).toHaveBeenCalledWith({ attachment_id: "attachment-1", mode: "state" });
    expect(renderer.resumeSequence()).toBe("11");
    expect(api.openAttachment).toHaveBeenCalledTimes(2);
    expect(api.detachAttachment).not.toHaveBeenCalled();
    await act(async () => { attachments.handleInput(new TextEncoder().encode("pwd\r")); });
    await waitFor(() => expect(api.sendInput).toHaveBeenCalledWith({ attachment_id: "attachment-0", data_base64: btoa("pwd\r") }));
    await act(async () => { await attachments.detach(); });
    await emit(checkpoint("attachment-1", "background second", "9"));
    await act(async () => { await attachments.connect(second); });
    expect(line(visibleTerminal().terminal)).toBe("background second");
    expect(api.openAttachment).toHaveBeenCalledTimes(2);
    await act(async () => { await attachments.closeSession(first); });
    await waitFor(() => expect(api.detachAttachment).toHaveBeenCalledWith({ attachment_id: "attachment-0" }));
    expect(api.detachAttachment).not.toHaveBeenCalledWith({ attachment_id: "attachment-1" });
    await emit(checkpoint("attachment-1", "still connected", "10"));
    expect(line(visibleTerminal().terminal)).toBe("still connected");
  });

  it("preserves a recovered session's cache when returning to its tab", async () => {
    let attachments!: ReturnType<typeof useSessionAttachments>;
    function TestComponent() {
      attachments = useSessionAttachments(renderer);
      return <>{attachments.controllers}</>;
    }
    render(<TestComponent />);
    act(() => { void attachments.connect(first); });
    await waitFor(() => expect(attachments.state.phase).toBe("attached"));
    await act(async () => { await attachments.reconnect(); });
    await emit(checkpoint("attachment-1", "recovered", "7"));
    act(() => { void attachments.connect(second); });
    await waitFor(() => expect(attachments.state.session?.session_id).toBe("second"));
    await waitFor(() => expect(attachments.state.phase).toBe("attached"));
    await act(async () => { await attachments.connect(first); });
    expect(line(visibleTerminal().terminal)).toBe("recovered");
    expect(renderer.resumeSequence()).toBe("7");
    expect(api.openAttachment).toHaveBeenCalledTimes(3);
  });

  it.each(["Tab closed", "Host removed"])("archives a removed interactive session after detaching its channel (%s)", async (reason) => {
    const session: SessionSummary = reason === "Host removed"
      ? { ...first, target: { kind: "ssh", host_id: "build-host", destination: "build.example" } }
      : first;
    const open = api.openAttachment.getMockImplementation()!;
    api.openAttachment.mockImplementation(async (...args) => {
      const result = await open(...args);
      result.attached.session = session;
      return result;
    });
    let attachments!: ReturnType<typeof useSessionAttachments>;
    function TestComponent() {
      attachments = useSessionAttachments(renderer);
      return <>{attachments.controllers}</>;
    }
    render(<TestComponent />);
    act(() => { void attachments.connect(session); });
    await waitFor(() => expect(attachments.state.phase).toBe("attached"));
    api.sessionCache.mockImplementation(async (action) => {
      if (action.kind === "archive") expect(api.detachAttachment).toHaveBeenCalledWith({ attachment_id: "attachment-0" });
      return { kind: "archived" };
    });
    if (reason === "Host removed") {
      await act(async () => { await attachments.disconnectHost("build-host", reason); });
    } else {
      act(() => attachments.retainSessions(new Set()));
    }
    await waitFor(() => expect(api.sessionCache).toHaveBeenCalledWith({
      kind: "archive", host_key: reason === "Host removed" ? "host:build-host" : "local", session_id: "first", reason,
      target: session.target, ...(reason === "Host removed" ? { mode: "finish" } : {}),
    }));
    expect(attachments.session_keys.size).toBe(0);
  });

  it("reports an archive failure after the final attachment is removed", async () => {
    const store = new NotificationStore();
    let attachments!: ReturnType<typeof useSessionAttachments>;
    function TestComponent() {
      attachments = useSessionAttachments(renderer);
      useWorkbenchNotifications(store, {
        workspace_error: null, keybindings_error: null, storage_error: attachments.storage_error,
        window_error: null, tasks: [], tasks_loaded: false,
      });
      return <>{attachments.controllers}</>;
    }
    render(<NotificationProvider store={store}><TestComponent /></NotificationProvider>);
    act(() => { void attachments.connect(first); });
    await waitFor(() => expect(attachments.state.phase).toBe("attached"));
    api.sessionCache.mockImplementation(async (action) => {
      if (action.kind === "archive") throw new Error("Archive failed: disk full");
      return { kind: "recorded" };
    });
    act(() => attachments.retainSessions(new Set()));
    await waitFor(() => expect(attachments.storage_error).toBe("Archive failed: disk full"));
    expect(attachments.state.session).toBeNull();
    expect(attachments.state.message).toBeNull();
    expect(store.snapshot().entries).toContainEqual(expect.objectContaining({ title: { id: "notifications.session_history" }, severity: "error", message: "Archive failed: disk full" }));
  });

  it("reports failures from a background session's real attachment controller", async () => {
    const store = new NotificationStore();
    let attachments!: ReturnType<typeof useSessionAttachments>;
    function TestComponent() {
      attachments = useSessionAttachments(renderer);
      return <>{attachments.controllers}</>;
    }
    render(<NotificationProvider store={store}><TestComponent /></NotificationProvider>);
    act(() => { void attachments.connect(first); });
    await waitFor(() => expect(attachments.state.phase).toBe("attached"));
    const background_id = attachments.state.attachment_id!;
    act(() => { void attachments.connect(second); });
    await waitFor(() => expect(attachments.state.session?.session_id).toBe("second"));
    await act(async () => channels.get(background_id)!({
      event_type: "attachment_error", attachment_id: background_id,
      code: "ssh_authentication_required", message: "Background authentication expired",
    }));
    expect(store.snapshot().entries).toContainEqual(expect.objectContaining({ severity: "error", message: "Background authentication expired" }));
    expect(attachments.state.session?.session_id).toBe("second");
  });

  it("reports identical failures from explicit retries outside the notification card", async () => {
    const store = new NotificationStore();
    let attachments!: ReturnType<typeof useSessionAttachments>;
    function TestComponent() {
      attachments = useSessionAttachments(renderer);
      return <>{attachments.controllers}</>;
    }
    render(<NotificationProvider store={store}><TestComponent /></NotificationProvider>);
    act(() => { void attachments.connect(first); });
    await waitFor(() => expect(attachments.state.phase).toBe("attached"));
    const attachment_id = attachments.state.attachment_id!;
    const failure = { code: "ssh_authentication_required", message: "Authentication expired" };
    await act(async () => channels.get(attachment_id)!({ event_type: "attachment_error", attachment_id, ...failure }));
    act(() => store.dismiss(store.snapshot().entries[0].id));
    api.openAttachment.mockRejectedValueOnce(failure);
    await act(async () => { await attachments.reconnect(); });
    await waitFor(() => expect(store.snapshot().entries).toContainEqual(expect.objectContaining({ message: failure.message, toast_visible: true })));
  });

  it("disconnects background streams only for the requested host", async () => {
    const remote: SessionSummary = { ...first, target: { kind: "ssh", host_id: "remote-host", destination: "example.test" } };
    const open = api.openAttachment.getMockImplementation()!;
    api.openAttachment.mockImplementation(async (...args) => {
      const result = await open(...args);
      if (args[0].target.kind === "ssh") result.attached.session = remote;
      return result;
    });
    let attachments!: ReturnType<typeof useSessionAttachments>;
    function TestComponent() {
      attachments = useSessionAttachments(renderer);
      return <>{attachments.controllers}</>;
    }
    render(<TestComponent />);
    act(() => { void attachments.connect(remote); });
    await waitFor(() => expect(attachments.state.phase).toBe("attached"));
    act(() => { void attachments.connect(second); });
    await waitFor(() => expect(attachments.state.session?.session_id).toBe("second"));
    await waitFor(() => expect(attachments.state.phase).toBe("attached"));
    await act(async () => { await attachments.disconnectHost("remote-host"); });
    expect(api.detachAttachment).toHaveBeenCalledExactlyOnceWith({ attachment_id: "attachment-0" });
    expect(attachments.state.session?.session_id).toBe("second");
    expect(attachments.state.phase).toBe("attached");
    await emit(checkpoint("attachment-1", "local unaffected"));
    expect(line(visibleTerminal().terminal)).toBe("local unaffected");
  });

});
