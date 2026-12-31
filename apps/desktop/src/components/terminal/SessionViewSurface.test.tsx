// @vitest-environment jsdom
import type { PaneUpdate } from "../../features/terminal/TabActivityContext";
import { act, cleanup, fireEvent, render as renderView, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { useState, type ComponentProps } from "react";
import { flushSync } from "react-dom";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { AttachmentViewState, SessionSummary, SessionView } from "../../lib/types";
import { sessionKey } from "../../features/targets/targets";
import { SessionViewSurface } from "./SessionViewSurface";
import { usePaneUndo } from "./usePaneUndo";
import type { PaneTermination } from "./PaneTerminationDialog";
import { TerminalAppearanceProvider } from "../../features/terminal/TerminalAppearanceContext";
import type { AppCommand, ShortcutPlatform } from "../../features/commands/types";
import { COMMAND_IDS } from "../../features/commands/commandIds";
import { CommandProvider } from "../../features/commands/CommandContext";
import { CommandDispatcher } from "../../features/commands/CommandDispatcher";
import { useCommandShortcuts } from "../../features/commands/useCommandShortcuts";
import { searchCommands } from "../../features/commands/commandSearch";
import type { XtermRenderer } from "../../features/terminal/XtermRenderer";
import type { PaneFocusRequest } from "../../features/terminal/terminalLocation";
import { initialAttachmentState } from "../../features/attachment/attachmentState";
import { NotificationProvider, useNotificationEnvironment } from "../../features/notifications/NotificationContext";
import { NotificationStore } from "../../features/notifications/NotificationStore";
import type { AttachmentNotifications } from "../../features/notifications/AttachmentNotifications";
import { publishLayoutOwnerChange, publishPaneDeparture, publishPaneResizeResult, publishSessionView, registerAttachmentControl } from "../../features/attachment/componentActions";

const mocks = vi.hoisted(() => ({
  request: vi.fn(), edit: vi.fn(), zoom: vi.fn(), resize: vi.fn(), divider: vi.fn(), mount: vi.fn(), unmount: vi.fn(),
  connect: vi.fn(), reconnect: vi.fn(), detach: vi.fn(), input: vi.fn(), toggle_input: vi.fn(),
  observe_output: vi.fn<(callback?: (update: PaneUpdate) => void) => void>(), attachment_state: null as AttachmentViewState | null,
  mounted_inputs: [] as ((data: Uint8Array) => void)[],
  delivery: vi.fn(),
}));
const secondary_renderer = vi.hoisted(() => {
  const status = { total: 0, current: 0, searching: false };
  const latest = { above_latest: false, new_output: false };
  return {
    latest,
    getFindSelection: vi.fn(() => ""),
    selectAllOutput: vi.fn(),
    canCopySelection: vi.fn(() => false),
    subscribeSelection: vi.fn((_listener: () => void) => () => {}),
    copySelection: vi.fn(),
    contextMenuTarget: vi.fn<XtermRenderer["contextMenuTarget"]>(),
    pasteText: vi.fn<XtermRenderer["pasteText"]>(),
    find: vi.fn(),
    navigateFind: vi.fn(),
    clearFind: vi.fn(),
    focus: vi.fn(),
    getFindStatus: () => status,
    subscribeFind: () => () => {},
    getLatestOutputStatus: () => latest,
    subscribeLatestOutput: () => () => {},
    getReviewDistance: () => 23,
    subscribeReviewDistance: () => () => {},
    jumpToLatestOutput: vi.fn(),
    liveCursorRect: vi.fn(),
    canRevealOnClick: vi.fn(() => true),
  };
});
vi.mock("../../lib/tauri", () => ({ sessionView: mocks.request, editPane: mocks.edit }));
vi.mock("../../features/attachment/useAttachment", () => ({
  useAttachment: (_renderer: unknown, _view_resize: boolean, on_live_output?: (update: PaneUpdate) => void,
    _follow?: boolean, delivery?: string) => {
    mocks.delivery(delivery);
    mocks.observe_output(on_live_output);
    return {
      state: mocks.attachment_state ?? { phase: "attached", has_applied_content: true, input_lease: { owned_by_client: true } },
      has_cached_content: true, reconnectOnInteraction: vi.fn(),
      connect: mocks.connect, reconnect: mocks.reconnect, detach: mocks.detach, handleInput: mocks.input, toggleInputLease: mocks.toggle_input, toggleResizeWithWindow: vi.fn(),
    };
  },
}));
vi.mock("./TerminalSurface", async () => {
  const { useEffect } = await import("react");
  const renderer = secondary_renderer;
  return { TerminalSurface: ({ onReady, onInput, ended_message, phase, input_owned, on_reconnect }: { onReady(renderer: unknown): void; onInput(data: Uint8Array): void; ended_message?: string | null; phase: string; input_owned?: boolean; on_reconnect?(): Promise<void> | void }) => {
    useEffect(() => {
      mocks.mount();
      mocks.mounted_inputs.push(onInput);
      onReady(renderer);
      return () => { mocks.unmount(); onReady(null); };
    }, []);
    return <div data-testid="terminal-surface" className="terminal-container" data-read-only={phase !== "attached" || !input_owned || undefined}>
      <div className="terminal-session"><textarea aria-label="Terminal input" /></div>
      {!ended_message && on_reconnect && ["disconnected", "error", "retry_wait"].includes(phase) && <div className="session-banner"><button onClick={on_reconnect}>Reconnect terminal</button></div>}
    </div>;
  } };
});

const session: SessionSummary = { target: { kind: "local" }, session_id: "root", view_id: "view", terminal_id: "a", name: "Root", status: "running", next_sequence: "0", terminal_size: { columns: 80, rows: 24, pixel_width: null, pixel_height: null } };
const terminal = (terminal_id: string) => ({ terminal_id, name: terminal_id, terminal_size: session.terminal_size, next_sequence: "0" });
const initial: SessionView = { session_id: "root", session_name: "Root", view_id: "view", revision: "0", canvas_size: session.terminal_size, zoomed_terminal_id: null, panes: [{ terminal_id: "a", left: 0, top: 0, columns: 80, rows: 24 }], layout: { kind: "terminal", terminal_id: "a" }, terminals: [terminal("a")] };
const split: SessionView = { ...initial, revision: "1", panes: [{ terminal_id: "a", left: 0, top: 0, columns: 40, rows: 24 }, { terminal_id: "b", left: 41, top: 0, columns: 39, rows: 24 }], layout: { kind: "split", axis: "horizontal", children: [{ kind: "terminal", terminal_id: "a" }, { kind: "terminal", terminal_id: "b" }] }, terminals: [terminal("a"), terminal("b")] };
const three: SessionView = {
  ...split,
  layout: { kind: "split", axis: "horizontal", children: ["a", "b", "c"].map((terminal_id) => ({ kind: "terminal" as const, terminal_id })) },
  panes: [split.panes[0], { ...split.panes[1], columns: 19 }, { ...split.panes[1], terminal_id: "c", left: 61, columns: 19 }],
  terminals: [...split.terminals, terminal("c")],
};
const props = () => ({ session, on_promoted: vi.fn(), on_select_terminal: vi.fn(), on_toggle_input: vi.fn(), phase: "attached" as const, hasSession: true, has_cached_content: true, onInput: vi.fn(), onReady: vi.fn() });
let stop_control: () => void;
let captured: WeakMap<HTMLElement, number>;
let notifications = new NotificationStore();
function render(ui: Parameters<typeof renderView>[0], options?: Parameters<typeof renderView>[1]) {
  return renderView(ui, { wrapper: ({ children }) => <NotificationProvider store={notifications}>{children}</NotificationProvider>, ...options });
}
beforeEach(() => {
  notifications = new NotificationStore();
  captured = new WeakMap();
  vi.stubGlobal("PointerEvent", class extends MouseEvent { readonly pointerId = 1; readonly isPrimary = true; });
  Object.defineProperty(HTMLElement.prototype, "setPointerCapture", { configurable: true, value(this: HTMLElement, pointer_id: number) { captured.set(this, pointer_id); } });
  Object.defineProperty(HTMLElement.prototype, "hasPointerCapture", { configurable: true, value(this: HTMLElement, pointer_id: number) { return captured.get(this) === pointer_id; } });
  Object.defineProperty(HTMLElement.prototype, "releasePointerCapture", { configurable: true, value(this: HTMLElement) { captured.delete(this); } });
  mocks.zoom.mockImplementation(async (terminal_id: string | null) => {
    publishSessionView({ session, attachment_id: "primary-owner", view: { ...split, revision: terminal_id ? "2" : "3", zoomed_terminal_id: terminal_id } });
  });
  mocks.resize.mockImplementation(async (_terminal_id: string, _direction: string, _amount: number, request_id: string) => {
    publishPaneResizeResult({ session, attachment_id: "primary-owner", request_id, view: {
      ...split, revision: "2", layout: { ...split.layout, ...{ weights: [2, 1] } },
      panes: [{ ...split.panes[0], columns: 53 }, { ...split.panes[1], left: 54, columns: 26 }],
    }, error: null });
  });
  mocks.divider.mockImplementation(async () => {});
  stop_control = registerAttachmentControl({
    attachmentId: () => "primary-owner", session: () => session, connection: () => ({ phase: "attached", error_code: null }),
    layoutOwned: () => true, setViewZoom: mocks.zoom, resizePane: mocks.resize, resizeDivider: mocks.divider,
    layoutLease: () => ({ held: true, owned_by_client: true }), requestResizeControl: async () => {},
    resizeWithWindow: () => false, toggleResizeWithWindow: async () => {},
    enqueueViewportResize: () => {}, proposeViewportSize: () => null,
    reconnect: async () => null, reset: () => {},
  });
});

afterEach(() => {
  cleanup(); stop_control();
  for (const method of ["setPointerCapture", "hasPointerCapture", "releasePointerCapture"]) Reflect.deleteProperty(HTMLElement.prototype, method);
  vi.unstubAllGlobals(); vi.clearAllMocks(); mocks.attachment_state = null; mocks.mounted_inputs = []; vi.useRealTimers();
  Object.assign(secondary_renderer.latest, { above_latest: false, new_output: false });
  secondary_renderer.canCopySelection.mockReturnValue(false);
  secondary_renderer.contextMenuTarget.mockReset();
});

function paneAction(name: string): HTMLButtonElement {
  if (!screen.queryByRole("button", { name })) {
    flushSync(() => fireEvent.click(screen.getByRole("button", { name: "Pane actions" })));
  }
  return screen.getByRole<HTMLButtonElement>("button", { name });
}

function observeLayout(held = true, owned = () => false) {
  stop_control();
  const acquire = vi.fn(async () => {});
  stop_control = registerAttachmentControl({
    attachmentId: () => "observer", session: () => session, connection: () => ({ phase: "attached", error_code: null }),
    layoutOwned: owned, layoutLease: () => ({ held: held || owned(), owned_by_client: owned() }),
    requestResizeControl: acquire, setViewZoom: mocks.zoom, resizePane: mocks.resize, resizeDivider: mocks.divider,
    resizeWithWindow: () => false, toggleResizeWithWindow: async () => {},
    enqueueViewportResize: () => {}, proposeViewportSize: () => null,
    reconnect: async () => null, reset: () => {},
  });
  return acquire;
}

function PickerSurface(surface: ComponentProps<typeof SessionViewSurface>) {
  const [origin, show] = useState<string | null>(null);
  const [pending, setPending] = useState<PaneTermination | null>(null);
  const [focus_request, setFocusRequest] = useState<PaneFocusRequest>();
  const enabled = !origin && !pending;
  return <SessionViewSurface {...surface} input_enabled={enabled} shortcuts_enabled={enabled} focus_request={focus_request}
    pane_termination={{ pending, show: setPending, dismiss: () => setPending(null) }}
    pane_picker={{ origin, show, dismiss(focus) { show(null); setFocusRequest(focus); } }} />;
}

describe("live pane placement", () => {
  const receipt = { session_id: "root", view_id: "view", terminal_id: "a", revision: "1", undo: null };
  const closed = { ...receipt, undo: { ticket: "undisplayed-secret", expires_at_ms: 987654321 } };
  const bounds = { left: 15, top: 15, width: 70, height: 70 };
  const floating: SessionView = {
    ...initial, revision: "1", panes: [{ terminal_id: "a", left: 12, top: 3, columns: 56, rows: 17 }],
    layout: { kind: "layers", tiled: null, floating: [{ terminal_id: "a", bounds }], detached: [] },
  };
  const detached: SessionView = {
    ...initial, revision: "2", panes: [],
    layout: { kind: "layers", tiled: null, floating: [], detached: ["a"] },
  };
  async function show(views: { session: SessionSummary; view: SessionView }[] = []) {
    mocks.request.mockResolvedValue(initial);
    const controls = { views, on_close: vi.fn(), on_empty: vi.fn() };
    const { container } = render(<CommandProvider value={{ dispatcher: new CommandDispatcher(), keybinding: () => undefined }}>
      <SessionViewSurface {...props()} pane_management={controls} />
    </CommandProvider>);
    await waitFor(() => expect(paneAction("Arrange pane…").disabled).toBe(false));
    fireEvent.click(paneAction("Arrange pane…"));
    return { controls, container };
  }

  it("renders an overlay, hides the last detached pane and docks it from the empty canvas", async () => {
    const { container, controls } = await show();
    mocks.edit.mockResolvedValue(receipt);
    mocks.request.mockResolvedValue(floating);
    fireEvent.click(await screen.findByText("Float over the grid"));
    expect(mocks.edit).toHaveBeenCalledWith(session.target, "a", { kind: "float", bounds }, initial, undefined);
    const pane = container.querySelector<HTMLElement>(".view-pane")!;
    await waitFor(() => expect(pane.dataset.floating).toBe("true"));
    expect(pane.style.zIndex).toBe("10");
    fireEvent.click(paneAction("Arrange pane…"));
    mocks.request.mockResolvedValue(detached);
    fireEvent.click(await screen.findByText("Detach pane"));
    await waitFor(() => expect(pane.hidden).toBe(true));
    expect(screen.queryByRole("textbox")).toBeNull();
    expect(controls.on_empty).not.toHaveBeenCalled();
    fireEvent.click(screen.getByText("Restore a detached pane…"));
    mocks.request.mockResolvedValue({ ...initial, revision: "3" });
    fireEvent.click(await screen.findByText("Dock a"));
    expect(mocks.edit).toHaveBeenLastCalledWith(session.target, "a", { kind: "dock" }, detached, undefined);
    await waitFor(() => expect(pane.hidden).toBe(false));
    expect(pane.style.zIndex).toBe("");
    expect(mocks.mount).toHaveBeenCalledOnce();
  });

  it("previews locally, drops stale gestures and sends one bounded edit on pointer release", async () => {
    mocks.request.mockResolvedValue(floating);
    const { container } = render(<SessionViewSurface {...props()}
      pane_management={{ views: [], on_close: vi.fn(), on_empty: vi.fn() }} />);
    const grab = await screen.findByRole("button", { name: "Move floating pane" });
    const canvas = container.querySelector<HTMLElement>(".view-panes")!;
    vi.spyOn(canvas, "getBoundingClientRect").mockReturnValue({ width: 800, height: 400 } as DOMRect);
    const start = { clientX: 160, clientY: 100, button: 0 };
    const move = { ...start, clientX: 240, clientY: 80 };
    fireEvent.pointerDown(grab, start);
    fireEvent.pointerMove(grab, move);
    expect(canvas.querySelector<HTMLElement>(".float-preview")?.style.left).toBe("25%");
    fireEvent.keyDown(window, { key: "Escape" });
    fireEvent.pointerUp(grab, move);
    expect(canvas.querySelector(".float-preview")).toBeNull();
    fireEvent.pointerDown(grab, start);
    const changed = { ...floating, revision: "2" };
    act(() => publishSessionView({ session, attachment_id: "primary-owner", view: changed }));
    expect(canvas.querySelector(".float-preview")).toBeNull();
    fireEvent.pointerUp(grab, move);
    expect(mocks.edit).not.toHaveBeenCalled();

    mocks.edit.mockResolvedValue(receipt);
    mocks.request.mockResolvedValue(changed);
    const handle = screen.getByRole("button", { name: "Resize floating pane" });
    fireEvent.pointerDown(handle, start);
    fireEvent.pointerMove(handle, move);
    const finish = { ...move, clientX: 790 };
    fireEvent.pointerMove(handle, finish);
    expect(mocks.edit).not.toHaveBeenCalled();
    await act(async () => fireEvent.pointerUp(handle, finish));
    expect(mocks.edit).toHaveBeenCalledExactlyOnceWith(session.target, "a", {
      kind: "float", bounds: { left: 15, top: 15, width: 85, height: 65 },
    }, changed, undefined);
  });

  it("checks percentage bounds before sending a reposition", async () => {
    await show();
    mocks.edit.mockResolvedValue(receipt);
    fireEvent.click(await screen.findByText("Set floating position and size…"));
    const field = await screen.findByLabelText("Left, top, width and height in percent");
    const submit = (value: string) => {
      fireEvent.change(field, { target: { value } });
      fireEvent.submit(field.closest("form")!);
    };
    submit("50 0 70 80");
    expect(await screen.findByText(/four whole percentages/)).toBeTruthy();
    expect(mocks.edit).not.toHaveBeenCalled();
    submit("20, 0, 70, 80");
    await waitFor(() => expect(mocks.edit).toHaveBeenCalledWith(session.target, "a", {
      kind: "float", bounds: { left: 20, top: 0, width: 70, height: 80 },
    }, initial, undefined));
  });

  it("offers only tiled anchors on this host and sends both observed revisions", async () => {
    const other = { ...session, session_id: "other", view_id: "destination", name: "Logs", terminal_id: "b" };
    const target: SessionView = { ...initial, session_id: "other", session_name: "Logs", view_id: "destination", revision: "8",
      terminals: [terminal("b")], layout: { kind: "terminal", terminal_id: "b" }, panes: [{ ...initial.panes[0], terminal_id: "b" }] };
    const { controls } = await show([
      { session: other, view: target },
      { session: { ...other, session_id: "third" }, view: { ...floating, session_name: "Overlay" } },
      { session: { ...other, session_id: "remote", target: { kind: "ssh", host_id: "remote", destination: "host.example" } },
        view: { ...target, session_name: "Remote" } },
    ]);
    mocks.edit.mockResolvedValue({ ...receipt, session_id: "other", view_id: "destination", revision: "9" });
    mocks.request.mockResolvedValueOnce(target).mockResolvedValueOnce(null);
    fireEvent.click(await screen.findByText("Move beside another pane…"));
    const anchor = await screen.findByText("Logs · Pane 1");
    expect(screen.queryByText(/Remote ·|Overlay ·/)).toBeNull();
    fireEvent.click(anchor);
    fireEvent.click(await screen.findByText("Below"));
    expect(mocks.edit).toHaveBeenCalledWith(session.target, "a", {
      kind: "move", anchor_id: "b", side: "below", percent: 50,
    }, initial, target);
    await waitFor(() => expect(controls.on_empty).toHaveBeenCalledWith(session));
    expect(controls.on_close).not.toHaveBeenCalled();
  });

  it("drops only the revoked renderer when another client closes a pane, then rejoins on undo", async () => {
    const controls = { views: [], on_close: vi.fn(), on_empty: vi.fn() };
    mocks.request.mockResolvedValue(split);
    render(<SessionViewSurface {...props()} pane_management={controls} />);
    await waitFor(() => expect(screen.getAllByLabelText("Terminal input")).toHaveLength(2));
    const remaining = { ...initial, revision: "2" };
    mocks.request.mockResolvedValue(remaining);
    // The view update can race the final attachment event in either order.
    act(() => publishSessionView({ session, attachment_id: "primary-owner", view: remaining }));
    act(() => publishPaneDeparture({ ...session, terminal_id: "b" }));
    await waitFor(() => expect(screen.getAllByLabelText("Terminal input")).toHaveLength(1));
    expect(controls.on_empty).not.toHaveBeenCalled();
    expect(controls.on_close).not.toHaveBeenCalled();
    act(() => publishSessionView({ session, attachment_id: "primary-owner", view: { ...split, revision: "3" } }));
    await waitFor(() => expect(screen.getAllByLabelText("Terminal input")).toHaveLength(2));
    expect(mocks.mount).toHaveBeenCalledTimes(3);
  });

  it("requires confirmation before closing and saves the ticket before removing the tab", async () => {
    const { controls } = await show();
    mocks.edit.mockResolvedValue(closed);
    mocks.request.mockResolvedValue(null);
    fireEvent.click(await screen.findByText("Close pane"));
    expect(mocks.edit).not.toHaveBeenCalled();
    fireEvent.click(await screen.findByRole("button", { name: "Close pane" }));
    expect(mocks.edit).toHaveBeenCalledWith(session.target, "a", { kind: "close" }, initial, undefined);
    await waitFor(() => expect(controls.on_empty).toHaveBeenCalledWith(session));
    expect(controls.on_close).toHaveBeenCalledWith(session, closed);
    expect(controls.on_close).toHaveBeenCalledBefore(controls.on_empty);
  });

  it("keeps an undo on transport failure and skips a dead process on the next attempt", async () => {
    const restored = vi.fn();
    const failed = vi.fn();
    const newer = { ...closed, terminal_id: "b", undo: { ...closed.undo, ticket: "newer" } };
    function Notices() {
      const { remember, notice } = usePaneUndo({ disabled: false, views: [], restored, failed });
      return <><button onClick={() => { remember(session, closed); remember(session, newer); }}>Save</button>{notice}</>;
    }
    mocks.edit.mockRejectedValueOnce({ code: "disconnected" })
      .mockRejectedValueOnce({ code: "session_not_found" }).mockResolvedValueOnce(receipt);
    mocks.request.mockResolvedValue(initial);
    render(<Notices />);
    fireEvent.click(screen.getByText("Save"));
    for (const id of ["b", "b", "a"]) {
      await act(async () => { fireEvent.click(screen.getByText("Undo close")); });
      expect(mocks.edit).toHaveBeenLastCalledWith(session.target, id,
        { kind: "undo", ticket: id === "a" ? closed.undo.ticket : newer.undo.ticket }, undefined);
    }
    expect(failed).toHaveBeenCalledTimes(2);
    expect(restored).toHaveBeenCalledExactlyOnceWith(session, initial, "a");
    expect(screen.queryByText("Undo close")).toBeNull();
  });

  it("allows one undo after the last tab closes and expires the next ticket locally", async () => {
    vi.useFakeTimers();
    const restored = vi.fn();
    const failed = vi.fn();
    function Notices() {
      const { remember, notice } = usePaneUndo({ disabled: false, views: [], restored, failed });
      return <><button onClick={() => remember(session, closed)}>Save</button>{notice}</>;
    }
    mocks.edit.mockResolvedValue(receipt);
    mocks.request.mockResolvedValue(initial);
    render(<Notices />);
    fireEvent.click(screen.getByText("Save"));
    expect(document.body.textContent).not.toContain("undisplayed-secret");
    const button = screen.getByText("Undo close");
    await act(async () => { fireEvent.click(button); fireEvent.click(button); });
    expect(mocks.edit).toHaveBeenCalledExactlyOnceWith(session.target, "a", { kind: "undo", ticket: closed.undo.ticket }, undefined);
    expect(restored).toHaveBeenCalledWith(session, initial, "a");
    expect(screen.queryByText("Undo close")).toBeNull();
    fireEvent.click(screen.getByText("Save"));
    act(() => vi.advanceTimersByTime(60_000));
    expect(screen.queryByText("Undo close")).toBeNull();
    expect(failed).not.toHaveBeenCalled();
  });
});

describe("pane action order and shortcut hints", () => {
  it("tracks the focused pane in visual order on the footer button, including while zoomed", async () => {
    const reversed = { ...split, panes: [...split.panes].reverse() };
    mocks.request.mockResolvedValue(reversed);
    render(<SessionViewSurface {...props()} />);
    await waitFor(() => expect(screen.getAllByLabelText("Terminal input")).toHaveLength(2));
    const [left, right] = screen.getAllByLabelText("Terminal input");
    const position = (index: number) => {
      const button = screen.getByRole("button", { name: "Pane actions" });
      expect(button.getAttribute("aria-description")).toBe(`Pane ${index} of 2`);
      expect(button.title).toBe(`Pane actions · Pane ${index} of 2`);
      expect(button.querySelector('svg[aria-hidden="true"] rect[fill="currentColor"]')?.getAttribute("x"))
        .toBe(index === 1 ? "3" : "12");
      expect(button.querySelector("title")).toBeNull();
    };
    act(() => left.focus());
    position(1);
    act(() => right.focus());
    position(2);
    act(() => publishSessionView({ session, attachment_id: "primary-owner",
      view: { ...reversed, revision: "2", zoomed_terminal_id: "a" } }));
    position(1);
    expect(mocks.request).toHaveBeenCalledOnce();
  });

  it("keeps the plain Pane actions button for a single shell", async () => {
    mocks.request.mockResolvedValue(initial);
    render(<SessionViewSurface {...props()} />);
    await waitFor(() => expect(mocks.request).toHaveBeenCalledOnce());
    const button = screen.getByRole("button", { name: "Pane actions" });
    expect(button.title).toBe("Pane actions");
    expect(button.hasAttribute("aria-description")).toBe(false);
    expect(button.querySelector('rect[fill="currentColor"]')).toBeNull();
  });

  it("returns from a pointer-opened menu to the same pane without running the highlighted command", async () => {
    mocks.request.mockResolvedValue(split);
    render(<PickerSurface {...props()} />);
    await waitFor(() => expect(screen.getAllByLabelText("Terminal input")).toHaveLength(2));
    const second = screen.getAllByLabelText("Terminal input")[1];
    act(() => second.focus());
    fireEvent.click(screen.getByRole("button", { name: "Pane actions" }), { detail: 1 });
    const group = screen.getByRole("group", { name: "Pane actions" });
    expect(document.activeElement).toBe(group);
    fireEvent.keyDown(group, { key: "ArrowDown" });
    const right = screen.getByRole("button", { name: "Split right" });
    expect(document.activeElement).toBe(right);
    fireEvent.keyDown(right, { key: "Escape" });
    await waitFor(() => expect(document.activeElement).toBe(second));
    expect(group.isConnected).toBe(false);
    expect(mocks.request).toHaveBeenCalledTimes(1);
  });

  it.each([
    ["pointer", "Enter"],
    ["keyboard", "Enter"],
    ["pointer", "Escape"],
  ] as const)("keeps a held key out of the shell after a %s-opened footer menu closes with %s", async (source, key) => {
    mocks.request.mockResolvedValue(split);
    render(<PickerSurface {...props()} />);
    await waitFor(() => expect(screen.getAllByLabelText("Terminal input")).toHaveLength(2));
    const second = screen.getAllByLabelText("Terminal input")[1];
    act(() => second.focus());
    const trigger = screen.getByRole("button", { name: "Pane actions" });
    if (source === "pointer") fireEvent.click(trigger, { detail: 1 });
    else {
      act(() => trigger.focus());
      fireEvent.keyDown(trigger, { key: "ArrowDown" });
    }
    const menu = screen.getByRole("group", { name: "Pane actions" });
    const select = within(menu).getByRole("button", { name: "Select all output" });
    act(() => select.focus());
    const held = { key, code: key };
    if (key === "Enter") {
      // jsdom doesn't synthesize the native button click on Enter keydown.
      expect(fireEvent.keyDown(select, held)).toBe(true);
      fireEvent.click(select, { detail: 0 });
    } else {
      expect(fireEvent.keyDown(select, held)).toBe(false);
    }
    await waitFor(() => expect(document.activeElement).toBe(second));
    expect(menu.isConnected).toBe(false);
    expect(secondary_renderer.selectAllOutput).toHaveBeenCalledTimes(key === "Enter" ? 1 : 0);
    const terminalKeyDown = vi.fn();
    second.addEventListener("keydown", terminalKeyDown);
    expect(fireEvent.keyDown(second, { ...held, repeat: true })).toBe(false);
    expect(terminalKeyDown).not.toHaveBeenCalled();
    fireEvent.keyUp(second, held);
    expect(fireEvent.keyDown(second, held)).toBe(true);
    expect(terminalKeyDown).toHaveBeenCalledOnce();
  });

  it.each(["macos", "other", "rebound"] as const)("selects the focused split from the footer and respects %s shortcuts", async (mode) => {
    mocks.request.mockResolvedValue(split);
    const actions = props();
    render(<PickerSurface {...actions} prefix_settings={{
      platform: mode === "macos" ? "macos" : "other",
      document: { schema_version: 1, overrides: [] },
      bindings: mode === "rebound" ? new Map([[COMMAND_IDS.newTab, { code: "KeyA", primary: true, shift: true }]]) : new Map(),
    }} />);
    await waitFor(() => expect(screen.getAllByLabelText("Terminal input")).toHaveLength(2));
    const second = screen.getAllByLabelText("Terminal input")[1];
    act(() => second.focus());
    const action = paneAction("Select all output");
    expect(action.getAttribute("aria-description")).toBe(mode === "macos" ? "⌘A" : mode === "other" ? "Ctrl+Shift+A" : null);
    fireEvent.click(action);
    await waitFor(() => expect(document.activeElement).toBe(second));
    expect(secondary_renderer.selectAllOutput).toHaveBeenCalledOnce();
    expect(mocks.input).not.toHaveBeenCalled();
    expect(actions.onInput).not.toHaveBeenCalled();
    expect(mocks.request).toHaveBeenCalledOnce();
  });

  it.each(["macos", "other", "rebound"] as const)("offers Copy only for a current selection and respects %s shortcuts", async (mode) => {
    mocks.request.mockResolvedValue(split);
    const actions = props();
    render(<PickerSurface {...actions} prefix_settings={{
      platform: mode === "macos" ? "macos" : "other",
      document: { schema_version: 1, overrides: [] },
      bindings: mode === "rebound" ? new Map([[COMMAND_IDS.newTab, { code: "KeyC", primary: true, shift: true }]]) : new Map(),
    }} />);
    await waitFor(() => expect(screen.getAllByLabelText("Terminal input")).toHaveLength(2));
    const second = screen.getAllByLabelText("Terminal input")[1];
    act(() => second.focus());
    const select = paneAction("Select all output");
    const copy = () => screen.queryByRole("button", { name: "Copy selection" });
    expect(copy()).toBeNull();
    const change = (selected: boolean) => act(() => {
      secondary_renderer.canCopySelection.mockReturnValue(selected);
      secondary_renderer.subscribeSelection.mock.lastCall![0]();
    });
    change(true);
    expect(copy()?.getAttribute("aria-description")).toBe(mode === "macos" ? "⌘C" : mode === "other" ? "Ctrl+Shift+C" : null);
    act(() => copy()!.focus());
    change(false);
    expect(copy()).toBeNull();
    expect(document.activeElement).toBe(select.closest('[role="group"]'));
    expect(secondary_renderer.copySelection).not.toHaveBeenCalled();
    change(true);
    fireEvent.click(copy()!);
    await waitFor(() => expect(document.activeElement).toBe(second));
    expect(secondary_renderer.copySelection).toHaveBeenCalledOnce();
    expect(secondary_renderer.selectAllOutput).not.toHaveBeenCalled();
    expect(mocks.input).not.toHaveBeenCalled();
    expect(actions.onInput).not.toHaveBeenCalled();
  });

  it("puts both splits first and shows the configured keys without changing button names", async () => {
    mocks.request.mockResolvedValue(split);
    render(<PickerSurface {...props()} prefix_settings={{
      platform: "macos",
      document: { schema_version: 1, overrides: [], prefix: { key: "Alt+A", bindings: [
        { command_id: "pane.split_right", key: "%" },
        { command_id: "pane.split_below", key: null },
      ] } },
      bindings: new Map([[COMMAND_IDS.findTerminal, { code: "KeyF", primary: true }]]),
    }} />);
    await waitFor(() => expect(screen.getAllByLabelText("Terminal input")).toHaveLength(2));
    const right = paneAction("Split right");
    const below = paneAction("Split below");
    const group = within(screen.getByRole("group", { name: "Pane actions" }));
    const buttons = group.getAllByRole("button");
    expect(buttons.slice(0, 2)).toEqual([right, below]);
    expect(right.getAttribute("aria-description")).toBe("Alt+A %");
    expect(below.querySelector("kbd")).toBeNull();
    expect(paneAction("Zoom pane").querySelector("kbd")?.textContent).toBe("Alt+A Z");
    expect(paneAction("Move to new session").querySelector("kbd")?.textContent).toBe("Alt+A !");
    expect(paneAction("Find in terminal").querySelector("kbd")?.textContent).toBe("⌘F");
    const last = buttons[buttons.length - 1];
    expect(last).toBe(paneAction("Terminate pane…"));
    expect(last.getAttribute("aria-description")).toBe("Alt+A X");
    expect(last.getAttribute("aria-haspopup")).toBe("dialog");
    expect(last.previousElementSibling?.getAttribute("role")).toBe("separator");
  });

  it("hides disabled prefix hints while retaining direct shortcuts", async () => {
    mocks.request.mockResolvedValue(initial);
    render(<PickerSurface {...props()} prefix_settings={{
      platform: "other",
      document: { schema_version: 1, overrides: [], prefix: { key: null, bindings: [] } },
      bindings: new Map([[COMMAND_IDS.findTerminal, { code: "KeyF", primary: true, shift: true }]]),
    }} />);
    await waitFor(() => expect(paneAction("Split below").disabled).toBe(false));
    expect(paneAction("Split right").querySelector("kbd")).toBeNull();
    expect(paneAction("Split below").querySelector("kbd")).toBeNull();
    expect(paneAction("Terminate pane…").querySelector("kbd")).toBeNull();
    expect(paneAction("Find in terminal").getAttribute("aria-description")).toBe("Ctrl+Shift+F");
  });
});

describe.each(["footer", "context"] as const)("%s menu edit shortcuts", (source) => {
  async function open(platform: ShortcutPlatform, { selection = true, rebound = false } = {}) {
    mocks.request.mockResolvedValue(split);
    secondary_renderer.canCopySelection.mockReturnValue(selection);
    const actions = props();
    render(<SessionViewSurface {...actions} prefix_settings={{
      platform, document: { schema_version: 1, overrides: [] },
      bindings: rebound ? new Map([
        [COMMAND_IDS.newTab, { code: "KeyA", primary: true, shift: platform !== "macos" }],
        [COMMAND_IDS.findTerminal, { code: "KeyC", primary: true, shift: platform !== "macos" }],
      ]) : new Map(),
    }} />);
    await waitFor(() => expect(screen.getAllByLabelText("Terminal input")).toHaveLength(2));
    const second = screen.getAllByLabelText<HTMLTextAreaElement>("Terminal input")[1];
    act(() => second.focus());
    if (source === "context") {
      secondary_renderer.contextMenuTarget.mockReturnValue({ input: second, mouse_tracking: false });
      fireEvent.contextMenu(second, { button: 2, clientX: 420, clientY: 120 });
    } else {
      fireEvent.click(screen.getByRole("button", { name: "Pane actions" }), { detail: 1 });
    }
    const menu = screen.getByRole(source === "context" ? "menu" : "group", { name: "Pane actions" });
    const item = (name: string) => within(menu).getByRole(source === "context" ? "menuitem" : "button", { name });
    expect(document.activeElement).toBe(menu);
    return { second, menu, item, actions };
  }

  function stroke(platform: ShortcutPlatform, letter: "A" | "C") {
    const code = `Key${letter}`;
    return platform === "macos" ? { code, key: letter.toLowerCase(), metaKey: true }
      : { code, key: letter, ctrlKey: true, shiftKey: true };
  }

  it.each([
    ["macos", "A", "menu"], ["macos", "C", "row"],
    ["other", "A", "row"], ["other", "C", "menu"],
  ] as const)("runs %s %s from the %s and protects the returned input until keyup", async (platform, letter, focus) => {
    const { second, menu, item, actions } = await open(platform);
    const target = focus === "menu" ? menu : item("Split right");
    act(() => target.focus());
    const shortcut = stroke(platform, letter);
    const action = item(letter === "A" ? "Select all output" : "Copy selection");
    expect(action.getAttribute("aria-keyshortcuts")).toBe(`${platform === "macos" ? "Meta" : "Control+Shift"}+${letter}`);
    expect(fireEvent.keyDown(target, shortcut)).toBe(false);
    await waitFor(() => expect(document.activeElement).toBe(second));
    expect(menu.isConnected).toBe(false);
    expect(fireEvent.keyDown(second, { ...shortcut, repeat: true })).toBe(false);
    fireEvent.keyUp(second, shortcut);
    expect(fireEvent.keyDown(second, shortcut)).toBe(true);
    expect(secondary_renderer.selectAllOutput).toHaveBeenCalledTimes(letter === "A" ? 1 : 0);
    expect(secondary_renderer.copySelection).toHaveBeenCalledTimes(letter === "C" ? 1 : 0);
    expect(mocks.request).toHaveBeenCalledOnce();
    expect(mocks.input).not.toHaveBeenCalled();
    expect(actions.onInput).not.toHaveBeenCalled();
  });

  it("leaves shortcuts assigned to app commands available to those commands", async () => {
    const { menu, item } = await open("other", { rebound: true });
    for (const [letter, name] of [["A", "Select all output"], ["C", "Copy selection"]] as const) {
      expect(item(name).hasAttribute("aria-keyshortcuts")).toBe(false);
      expect(fireEvent.keyDown(menu, stroke("other", letter))).toBe(true);
    }
    expect(document.activeElement).toBe(menu);
    expect(secondary_renderer.copySelection).not.toHaveBeenCalled();
    expect(secondary_renderer.selectAllOutput).not.toHaveBeenCalled();
  });

  it("ignores composition, key repeats and unshifted Control shortcuts", async () => {
    const { item } = await open("other");
    const row = item("Split right");
    act(() => row.focus());
    for (const letter of ["A", "C"] as const) {
      const shortcut = stroke("other", letter);
      expect(fireEvent.keyDown(row, { ...shortcut, isComposing: true })).toBe(true);
      expect(fireEvent.keyDown(row, { ...shortcut, keyCode: 229 })).toBe(true);
      expect(fireEvent.keyDown(row, { ...shortcut, shiftKey: false })).toBe(true);
      fireEvent.keyDown(row, { ...shortcut, repeat: true });
      fireEvent.keyUp(row, shortcut);
    }
    expect(document.activeElement).toBe(row);
    expect(secondary_renderer.copySelection).not.toHaveBeenCalled();
    expect(secondary_renderer.selectAllOutput).not.toHaveBeenCalled();
  });

  it("keeps the menu open when there is no selection to copy", async () => {
    const { menu, item } = await open("macos", { selection: false });
    if (source === "context") expect(item("Copy selection").hasAttribute("aria-keyshortcuts")).toBe(false);
    fireEvent.keyDown(menu, stroke("macos", "C"));
    expect(document.activeElement).toBe(menu);
    expect(secondary_renderer.copySelection).not.toHaveBeenCalled();
  });
});

describe("terminal context menu", () => {
  const pointer = { button: 2, clientX: 420, clientY: 120 };
  const menu = () => screen.getByRole("menu", { name: "Pane actions" });
  const item = (name: string) => within(menu()).getByRole<HTMLButtonElement>("menuitem", { name });

  async function mount(mode: "live" | "read-only" | "retained" = "live", dispatcher?: CommandDispatcher) {
    mocks.attachment_state = {
      ...initialAttachmentState(), session: { ...session, terminal_id: "b" },
      phase: mode === "retained" ? "ended" : "attached",
      input_lease: { held: true, owned_by_client: mode === "live" },
      shell_state: dispatcher ? {
        shell_type: "zsh", cwd: "/work/build", cwd_display: "~/build", running_command: null,
        prompt_phase: "at_prompt", tui_hint: "inline", revision: "1", observed_sequence: "0",
      } : null,
    };
    mocks.request.mockResolvedValue(split);
    const actions = { ...props(), input_owned: true };
    const surface = <SessionViewSurface {...actions} />;
    const mounted = render(dispatcher
      ? <CommandProvider value={{ dispatcher, keybinding: () => undefined }}>{surface}</CommandProvider>
      : surface);
    await waitFor(() => expect(screen.getAllByLabelText("Terminal input")).toHaveLength(2));
    const [first, second] = screen.getAllByLabelText<HTMLTextAreaElement>("Terminal input");
    secondary_renderer.contextMenuTarget.mockReturnValue({ input: second, mouse_tracking: false });
    act(() => first.focus());
    return { first, second, actions, mounted };
  }

  function open(target: HTMLElement) {
    fireEvent.mouseDown(target, pointer);
    expect(fireEvent.contextMenu(target, pointer)).toBe(false);
    expect(menu().contains(document.activeElement)).toBe(true);
  }

  it("targets the inactive split under the pointer and returns there on Escape", async () => {
    const { second, actions } = await mount();
    open(screen.getAllByTestId("terminal-surface")[1]);
    expect(screen.getByRole("button", { name: "Pane actions" }).getAttribute("aria-description")).toBe("Pane 2 of 2");
    fireEvent.keyDown(document.activeElement!, { key: "Escape" });
    expect(screen.queryByRole("menu")).toBeNull();
    expect(document.activeElement).toBe(second);
    expect(mocks.request).toHaveBeenCalledOnce();
    expect(mocks.input).not.toHaveBeenCalled();
    expect(actions.onInput).not.toHaveBeenCalled();
  });

  it.each([
    ["live", "New tab here", "New shell in last folder…"],
    ["retained", "New shell in last folder…", "New tab here"],
  ] as const)("offers only the %s split's own folder once the command catches up with focus", async (mode, label, other) => {
    const dispatcher = new CommandDispatcher();
    const run = vi.fn();
    const pane = { session_key: sessionKey(session), view_id: split.view_id, terminal_id: "b", ended: mode === "retained" };
    function command(terminal_id: string, detail: string): AppCommand {
      return {
        id: COMMAND_IDS.newTab, category: "Terminal", title: "New Tab", detail, enabled: true, run,
        isEnabled: (args) => !args.pane || (args.pane.session_key === pane.session_key &&
          args.pane.view_id === pane.view_id && args.pane.terminal_id === terminal_id),
      };
    }
    dispatcher.update([command("a", "~/source")], true, vi.fn());
    const { first, second, actions } = await mount(mode, dispatcher);
    expect(document.activeElement).toBe(first);
    open(second);
    expect(within(menu()).queryByRole("menuitem", { name: label })).toBeNull();
    expect(menu().textContent).not.toContain("~/source");
    const current = command("b", "~/build");
    act(() => dispatcher.update([current], false, vi.fn()));
    expect(within(menu()).queryByRole("menuitem", { name: label })).toBeNull();
    act(() => dispatcher.update([current], true, vi.fn()));
    expect(within(menu()).queryByRole("menuitem", { name: other })).toBeNull();
    expect(item(label).textContent).toContain("~/build");
    expect(run).not.toHaveBeenCalled();
    fireEvent.click(item(label));
    expect(run).toHaveBeenCalledExactlyOnceWith({ pane });
    expect(screen.queryByRole("menu")).toBeNull();
    expect(mocks.input).not.toHaveBeenCalled();
    expect(actions.onInput).not.toHaveBeenCalled();
  });

  it.each(["read-only", "retained"] as const)("copies the %s pane's selection without allowing paste", async (mode) => {
    const { second, actions } = await mount(mode);
    secondary_renderer.contextMenuTarget.mockReturnValue({ input: second, mouse_tracking: true });
    secondary_renderer.canCopySelection.mockReturnValue(true);
    open(second);
    expect(item("Paste").disabled).toBe(true);
    fireEvent.click(item("Copy selection"));
    expect(secondary_renderer.copySelection).toHaveBeenCalledOnce();
    expect(screen.queryByRole("menu")).toBeNull();
    expect(document.activeElement).toBe(second);
    expect(secondary_renderer.pasteText).not.toHaveBeenCalled();
    expect(mocks.input).not.toHaveBeenCalled();
    expect(actions.onInput).not.toHaveBeenCalled();
    expect(mocks.unmount).not.toHaveBeenCalled();
  });

  it("reads the clipboard only after choosing Paste and returns to the same input", async () => {
    const { second } = await mount();
    const readText = vi.fn(async () => "one\ntwo");
    vi.stubGlobal("navigator", { clipboard: { readText } });
    open(second);
    expect(document.activeElement).toBe(menu());
    expect(item("Copy selection").disabled).toBe(true);
    expect(item("Paste").disabled).toBe(false);
    fireEvent.keyDown(menu(), { key: "Enter" });
    fireEvent.keyUp(menu(), { key: "Enter" });
    expect(readText).not.toHaveBeenCalled();
    await act(async () => fireEvent.click(item("Paste")));
    expect(readText).toHaveBeenCalledOnce();
    expect(document.activeElement).toBe(second);
    expect(secondary_renderer.pasteText).toHaveBeenCalledExactlyOnceWith("one\ntwo", second);
  });

  it.each(["focus", "ownership", "typing", "tab", "unmount"])("drops a pending clipboard read after a change in %s", async (change) => {
    const { first, second, actions, mounted } = await mount();
    let finish!: (text: string) => void;
    const readText = vi.fn(() => new Promise<string>((resolve) => { finish = resolve; }));
    vi.stubGlobal("navigator", { clipboard: { readText } });
    open(second);
    fireEvent.click(item("Paste"));
    expect(readText).toHaveBeenCalledOnce();
    if (change === "focus") act(() => { first.focus(); second.focus(); });
    if (change === "typing") fireEvent.keyDown(second, { key: "a" });
    if (change === "ownership") {
      mocks.attachment_state!.input_lease = { held: true, owned_by_client: false };
      mounted.rerender(<SessionViewSurface {...actions} />);
    }
    if (change === "tab") mounted.rerender(<SessionViewSurface {...actions} selected_session_key="another" />);
    if (change === "unmount") mounted.unmount();
    await act(async () => finish("stale"));
    expect(secondary_renderer.pasteText).not.toHaveBeenCalled();
    expect(notifications.snapshot().entries).toEqual([]);
  });

  it("suggests a native paste after clipboard access fails without exposing permission details", async () => {
    const { second } = await mount();
    vi.stubGlobal("navigator", { clipboard: { readText: async () => { throw Error("permission details"); } } });
    open(second);
    await act(async () => fireEvent.click(item("Paste")));
    expect(secondary_renderer.pasteText).not.toHaveBeenCalled();
    expect(notifications.snapshot().entries).toMatchObject([
      { title: { id: "terminal.paste_failed" }, message: { id: "terminal.paste_hint" } },
    ]);
  });

  it("dismisses stale actions and restores focus when history replaces the active xterm", async () => {
    const { second } = await mount();
    open(second);
    const replacement = document.createElement("textarea");
    secondary_renderer.contextMenuTarget.mockReturnValue({ input: replacement, mouse_tracking: false });
    await act(async () => second.replaceWith(replacement));
    expect(screen.queryByRole("menu")).toBeNull();
    expect(document.activeElement).toBe(replacement);
  });

  it.each([
    ["Split right", "horizontal"],
    ["Split below", "vertical"],
  ] as const)("applies %s to the clicked pane instead of the previously active pane", async (label, axis) => {
    const { second } = await mount();
    open(second);
    mocks.request.mockResolvedValue(three);
    await act(async () => { fireEvent.click(item(label)); });
    expect(mocks.request).toHaveBeenLastCalledWith(session.target, expect.objectContaining({ kind: "split", terminal_id: "b", axis }));
    expect(screen.queryByRole("menu")).toBeNull();
  });

  it("leaves mouse tracking to the terminal and ignores a missing or foreign renderer input", async () => {
    const { first, second } = await mount();
    secondary_renderer.contextMenuTarget.mockReturnValue({ input: second, mouse_tracking: true });
    expect(fireEvent.mouseDown(second, pointer)).toBe(true);
    fireEvent.contextMenu(second, pointer);
    expect(screen.queryByRole("menu")).toBeNull();
    for (const target of [undefined, { input: first, mouse_tracking: false }]) {
      secondary_renderer.contextMenuTarget.mockReturnValue(target);
      fireEvent.mouseDown(second, pointer);
      fireEvent.contextMenu(second, pointer);
      expect(screen.queryByRole("menu")).toBeNull();
    }
  });

  it.each([
    { key: "F10", shiftKey: true },
    { key: "ContextMenu", shiftKey: false },
  ])("opens with $key and selects output without sending input", async ({ key, shiftKey }) => {
    const { second, actions } = await mount();
    act(() => second.focus());
    expect(fireEvent.keyDown(second, { key, code: key, shiftKey })).toBe(false);
    fireEvent.click(item("Select all output"));
    expect(secondary_renderer.selectAllOutput).toHaveBeenCalledOnce();
    expect(document.activeElement).toBe(second);
    expect(mocks.input).not.toHaveBeenCalled();
    expect(actions.onInput).not.toHaveBeenCalled();
  });

  it("discards an open menu when switching away, even if the pane remains mounted", async () => {
    const { second, mounted, actions } = await mount();
    open(second);
    mounted.rerender(<SessionViewSurface {...actions} selected_session_key="other" />);
    expect(screen.queryByRole("menu")).toBeNull();
    mounted.rerender(<SessionViewSurface {...actions} />);
    expect(second.isConnected).toBe(true);
    expect(screen.queryByRole("menu")).toBeNull();
  });
});

describe("pane termination", () => {
  const terminate = () => fireEvent.click(paneAction("Terminate pane…"));
  const confirmation = () => screen.getByRole("dialog", { name: "Terminate pane" });
  const kills = () => mocks.request.mock.calls.filter(([, action]) => action.kind === "kill_terminal");
  const prefix = { key: "b", code: "KeyB", ctrlKey: true };
  const x = { key: "x", code: "KeyX" };
  const prefix_settings = { document: { schema_version: 1 as const, overrides: [] }, bindings: new Map(), platform: "other" as const };

  it("reviews the secondary pane from prefix help and cancels safely when the layout changes", async () => {
    mocks.request.mockResolvedValue(split);
    const shell = {
      shell_type: "zsh", cwd: "/work/build", cwd_display: "~/build", running_command: "cargo check",
      prompt_phase: "running", tui_hint: "inline", revision: "1", observed_sequence: "1",
    } as const;
    mocks.attachment_state = {
      ...initialAttachmentState(), phase: "attached", session: { ...session, terminal_id: "b" }, shell_state: shell,
    };
    const actions = props();
    render(<PickerSurface {...actions} prefix_settings={prefix_settings}
      shell_state={{ ...shell, cwd: "/work/src", cwd_display: "~/src", running_command: "editor" }} />);
    await waitFor(() => expect(screen.getAllByLabelText("Terminal input")).toHaveLength(2));
    const input = screen.getAllByLabelText("Terminal input")[1];
    act(() => input.focus());
    fireEvent.keyDown(input, prefix);
    expect(screen.queryByText("Terminate pane…")).toBeNull();
    fireEvent.keyDown(input, { key: "?", code: "Slash", shiftKey: true });
    expect(screen.getByText("Terminate pane…").querySelector("kbd")?.textContent).toBe("X");
    fireEvent.keyDown(input, { ...x, repeat: true });
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(fireEvent.keyDown(input, x)).toBe(false);
    const dialog = confirmation();
    expect(dialog.textContent).toContain("Pane 2 of 2");
    expect(dialog.querySelector('.session-action-identity rect[fill="currentColor"]')?.getAttribute("x")).toBe("12");
    expect(dialog.textContent).toContain("cargo check · ~/build");
    expect(dialog.textContent).not.toContain("editor");
    expect(document.activeElement).toBe(within(dialog).getByRole("button", { name: "Cancel" }));
    const button = within(dialog).getByRole("button", { name: "Terminate pane" });
    act(() => publishSessionView({ session, attachment_id: "primary-owner", view: { ...split, revision: "2" } }));
    expect(dialog.isConnected).toBe(false);
    button.click();
    expect(kills()).toEqual([]);
    expect(mocks.input).not.toHaveBeenCalled();
    expect(actions.onInput).not.toHaveBeenCalled();
  });

  it("honors a remapped shortcut, blocks stale tabs and warns before ending the last pane", async () => {
    mocks.request.mockResolvedValue(initial);
    const actions = props();
    const settings = { ...prefix_settings, document: { ...prefix_settings.document,
      prefix: { key: "Ctrl+B", bindings: [{ command_id: "pane.terminate", key: "K" }] },
    } };
    const mounted = render(<PickerSurface {...actions} prefix_settings={settings} selected_session_key="other" />);
    const input = screen.getByLabelText("Terminal input");
    await waitFor(() => expect(mocks.request).toHaveBeenCalledOnce());
    const k = { key: "k", code: "KeyK" };
    fireEvent.keyDown(input, prefix);
    fireEvent.keyDown(input, k);
    expect(screen.queryByRole("dialog")).toBeNull();
    mounted.rerender(<PickerSurface {...actions} prefix_settings={settings} />);
    fireEvent.keyDown(input, prefix);
    fireEvent.keyDown(input, x);
    expect(screen.queryByRole("dialog")).toBeNull();
    fireEvent.keyDown(input, prefix);
    fireEvent.keyDown(input, k);
    expect(confirmation().textContent).toContain("ends the session for everyone");
    fireEvent.keyDown(confirmation(), { key: "Escape", code: "Escape" });
    await waitFor(() => expect(document.activeElement).toBe(input));
    expect(kills()).toEqual([]);
    expect(actions.onInput).not.toHaveBeenCalled();
  });

  it("warns about the only pane, defaults to Cancel and restores input on Escape", async () => {
    mocks.request.mockResolvedValue(initial);
    const actions = props();
    render(<PickerSurface {...actions} />);
    await waitFor(() => expect(paneAction("Terminate pane…").disabled).toBe(false));
    terminate();
    const dialog = confirmation();
    expect(dialog.textContent).toContain("ends the session for everyone");
    expect(dialog.textContent).toContain("Root");
    expect(dialog.textContent).toContain("local");
    expect(document.activeElement).toBe(screen.getByRole("button", { name: "Cancel" }));
    for (const input of mocks.mounted_inputs) input(new Uint8Array([13]));
    expect(actions.onInput).not.toHaveBeenCalled();
    fireEvent.keyDown(dialog, { key: "Escape", code: "Escape" });
    await waitFor(() => expect(document.activeElement).toBe(screen.getByLabelText("Terminal input")));
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(kills()).toEqual([]);
  });

  it("targets only the confirmed zoomed pane and keeps its final screen mounted", async () => {
    mocks.request.mockResolvedValue({ ...split, zoomed_terminal_id: "b", panes: [...split.panes].reverse() });
    render(<PickerSurface {...props()} />);
    await waitFor(() => expect(paneAction("Terminate pane…").disabled).toBe(false));
    terminate();
    expect(confirmation().textContent).toContain("Pane 2 of 2");
    expect(confirmation().querySelector('.session-action-identity rect[fill="currentColor"]')?.getAttribute("x")).toBe("12");
    expect(confirmation().textContent).toContain("Other panes keep running");
    expect(kills()).toEqual([]);
    const button = screen.getByRole("button", { name: "Terminate pane" });
    await act(async () => { button.click(); button.click(); });
    expect(kills()).toEqual([[session.target, { kind: "kill_terminal", terminal_id: "b" }]]);
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(mocks.unmount).not.toHaveBeenCalled();
  });

  it.each(["layout", "focus", "exit", "disconnect", "tab"] as const)(
    "discards an open confirmation after a change in %s", async (change) => {
      mocks.request.mockResolvedValue(split);
      const actions = props();
      const { rerender } = render(<PickerSurface {...actions} />);
      await waitFor(() => expect(screen.getAllByLabelText("Terminal input")).toHaveLength(2));
      terminate();
      const button = screen.getByRole("button", { name: "Terminate pane" });
      if (change === "tab") rerender(<PickerSurface {...actions} selected_session_key="another-host" />);
      else if (change === "disconnect") rerender(<PickerSurface {...actions} phase="disconnected" />);
      else if (change === "focus") act(() => screen.getAllByLabelText("Terminal input")[1].focus());
      else act(() => publishSessionView({ session, attachment_id: "primary-owner",
        view: { ...(change === "exit" ? initial : split), revision: "2" },
      }));
      expect(screen.queryByRole("dialog")).toBeNull();
      button.click();
      expect(kills()).toEqual([]);
    },
  );
});

function trackPreviousPane() {
  const on_pane_commands = vi.fn<(commands: AppCommand[]) => void>();
  const previous = () => on_pane_commands.mock.lastCall![0].find((command) => command.id === "pane.previous")!;
  return { on_pane_commands, previous };
}

it("marks the focused side of a split independently of dimming", async () => {
  mocks.request.mockResolvedValue(split);
  const { container } = render(<SessionViewSurface {...props()} />);
  const panes = container.querySelector<HTMLElement>(".view-panes")!;
  await waitFor(() => expect(panes.hasAttribute("data-split")).toBe(true));
  expect(panes.dataset.dimInactive).toBe("false");
  const [first, second] = screen.getAllByLabelText("Terminal input");
  for (const input of [second, first]) {
    act(() => input.focus());
    expect(panes.querySelectorAll('.view-pane[data-active="true"]')).toHaveLength(1);
    expect(panes.querySelector('.view-pane[data-active="true"]')).toBe(input.closest(".view-pane"));
  }
});

it("limits dimming and the divider marker to visible splits and keeps focus changes local", async () => {
  const storage_key = "ctmux.desktop.dim_inactive_panes";
  localStorage.setItem(storage_key, "true");
  mocks.request.mockResolvedValue(initial);
  const actions = props();
  const { container } = render(<TerminalAppearanceProvider><SessionViewSurface {...actions} /></TerminalAppearanceProvider>);
  localStorage.removeItem(storage_key);
  const panes = container.querySelector<HTMLElement>(".view-panes")!;
  const publish = (view: SessionView) => act(() => publishSessionView({ session, attachment_id: "primary-owner", view }));
  await waitFor(() => expect(mocks.request).toHaveBeenCalledOnce());
  expect(panes.dataset.dimInactive).toBe("false");
  expect(panes.hasAttribute("data-split")).toBe(false);
  publish(split);
  expect(panes.dataset.dimInactive).toBe("true");
  const [first, second] = screen.getAllByLabelText("Terminal input");
  act(() => second.focus());
  expect(first.closest(".view-pane")?.getAttribute("data-active")).toBe("false");
  expect(second.closest(".view-pane")?.getAttribute("data-active")).toBe("true");
  expect(actions.on_select_terminal).not.toHaveBeenCalled();
  publish({ ...split, revision: "2", zoomed_terminal_id: "a" });
  expect(panes.dataset.dimInactive).toBe("false");
  expect(panes.hasAttribute("data-split")).toBe(false);
  publish({ ...split, revision: "3" });
  expect(panes.dataset.dimInactive).toBe("true");
  expect(panes.hasAttribute("data-split")).toBe(true);
});

describe("local split focus", () => {
  const attached = { ...initialAttachmentState(), phase: "attached", session: { ...session, terminal_id: "b" } } as const;

  it.each(["menu", "palette", "prefix"])("focuses the attached pane from the %s and remembers the original", async (source) => {
    mocks.request.mockResolvedValueOnce(initial).mockResolvedValue(split);
    mocks.attachment_state = attached;
    const { previous, on_pane_commands } = trackPreviousPane();
    render(<SessionViewSurface {...props()} on_pane_commands={on_pane_commands}
      prefix_settings={{ document: { schema_version: 1, overrides: [] }, bindings: new Map(), platform: "other" }} />);
    const command = () => on_pane_commands.mock.lastCall?.[0].find((item) => item.id === "pane.split_right");
    await waitFor(() => expect(command()?.enabled).toBe(true));
    const first = screen.getByLabelText("Terminal input");
    act(() => first.focus());
    if (source === "menu") fireEvent.click(paneAction("Split right"));
    if (source === "palette") {
      act(() => first.blur());
      await act(async () => { await command()!.run(); });
    }
    if (source === "prefix") {
      fireEvent.keyDown(first, { key: "b", code: "KeyB", ctrlKey: true });
      fireEvent.keyDown(first, { key: "v", code: "KeyV" });
    }
    await waitFor(() => expect(screen.getAllByLabelText("Terminal input")).toHaveLength(2));
    const second = screen.getAllByLabelText("Terminal input")[1];
    await waitFor(() => expect(document.activeElement).toBe(second));
    expect(previous().enabled).toBe(true);
    act(() => { void previous().run(); });
    await waitFor(() => expect(document.activeElement).toBe(first));
    expect(mocks.unmount).not.toHaveBeenCalled();
  });

  it.each(["none", "typing", "pointer", "dialog", "another view", "another tab"])(
    "waits for the reply and attachment, respecting a newer action (%s)", async (change) => {
      let resolve!: (result: SessionView) => void;
      const response = new Promise<SessionView>((done) => { resolve = done; });
      mocks.request.mockResolvedValueOnce(initial).mockReturnValueOnce(response).mockResolvedValue(split);
      mocks.attachment_state = { ...attached, phase: "connecting" };
      const actions = props();
      const workspace = (selected = true) => <>
        <button>Outside</button>
        <SessionViewSurface {...actions} selected_session_key={selected ? sessionKey(session) : "other"} />
      </>;
      const { rerender } = render(workspace());
      await waitFor(() => expect(paneAction("Split right").disabled).toBe(false));
      const first = screen.getByLabelText("Terminal input");
      act(() => first.focus());
      fireEvent.click(paneAction("Split right"));
      const publish = (view: SessionView) => act(() => publishSessionView({ session, attachment_id: "primary-owner", view }));
      publish(split);
      const second = screen.getAllByLabelText("Terminal input")[1];
      // The menu owned focus until selection. Restore input before the reply.
      await waitFor(() => expect(document.activeElement).toBe(first));
      if (change === "typing") fireEvent.keyDown(first, { key: "t", code: "KeyT" });
      if (change === "another view") publish({ ...split, revision: "2" });
      if (change === "another tab") rerender(workspace(false));
      await act(async () => resolve(split));
      expect(document.activeElement).toBe(first);
      const outside = screen.getByRole("button", { name: "Outside" });
      if (change === "dialog") act(() => outside.focus());
      if (change === "pointer") fireEvent.pointerDown(first);
      mocks.attachment_state = attached;
      rerender(workspace());
      await act(() => new Promise<void>((done) => requestAnimationFrame(() => done())));
      expect(document.activeElement).toBe(change === "none" ? second : change === "dialog" ? outside : first);
    },
  );

  it("leaves input on the original pane when another client splits", async () => {
    mocks.request.mockResolvedValue(initial);
    mocks.attachment_state = attached;
    render(<SessionViewSurface {...props()} />);
    await waitFor(() => expect(mocks.request).toHaveBeenCalledOnce());
    const first = screen.getByLabelText("Terminal input");
    act(() => first.focus());
    act(() => publishSessionView({ session, attachment_id: "primary-owner", view: split }));
    await waitFor(() => expect(mocks.connect).toHaveBeenCalledOnce());
    expect(mocks.connect.mock.calls[0][1].focus_on_connect).toBe(false);
    expect(document.activeElement).toBe(first);
  });
});

describe("focused pane input control", () => {
  const secondary: AttachmentViewState = {
    ...initialAttachmentState(), phase: "attached", session: { ...session, terminal_id: "b" },
    input_lease: { held: true, owned_by_client: true },
  };
  const button = (name: string) => screen.getByRole<HTMLButtonElement>("button", { name });
  const nextFrame = () => act(() => new Promise<void>((done) => requestAnimationFrame(() => done())));

  async function mount() {
    mocks.request.mockResolvedValue(split);
    mocks.attachment_state = secondary;
    const on_toggle_input = vi.fn();
    const on_pane_commands = vi.fn<(commands: AppCommand[]) => void>();
    const actions = { ...props(), on_toggle_input, on_pane_commands };
    type Change = Partial<ComponentProps<typeof SessionViewSurface>>;
    const workspace = (change: Change = {}) => <>
      <button>Outside</button>
      <SessionViewSurface {...actions} {...change} />
    </>;
    const { rerender } = render(workspace());
    await waitFor(() => expect(mocks.connect).toHaveBeenCalledOnce());
    const command = () => on_pane_commands.mock.lastCall![0].find((item) => item.id === COMMAND_IDS.toggleInput)!;
    const update = (change?: Change) => rerender(workspace(change));
    return { command, update, on_toggle_input, inputs: screen.getAllByLabelText("Terminal input") };
  }

  it("shows the borrow window, explicit decisions and the lender's reclaim action", async () => {
    const { command, update, on_toggle_input } = await mount();
    const pending = { request_id: 8, requester: "agent", by_client: false, remaining_ms: 4900,
      request: { mode: "borrow", timeout: { idle_ms: 30000 } } } as const;
    update({ input_owned: true, input_control: { revision: 1, pending } });
    expect(screen.getByText("agent asks to borrow input (30s idle limit)")).toBeTruthy();
    expect(screen.getByText("Transfer in 5s")).toBeTruthy();
    expect(command()).toMatchObject({ enabled: true, title: "Keep input" });
    fireEvent.click(button("Keep input"));
    expect(on_toggle_input).toHaveBeenLastCalledWith("decline");
    fireEvent.click(button("Allow now"));
    expect(on_toggle_input).toHaveBeenLastCalledWith("allow");
    update({ input_owned: false, input_control: { revision: 2,
      borrowed: { lent_by_client: true, remaining_ms: 30000, timeout: pending.request.timeout } } });
    expect(command()).toMatchObject({ enabled: true, title: "Reclaim input" });
    fireEvent.click(button("Reclaim input"));
    expect(on_toggle_input).toHaveBeenLastCalledWith();
    expect(screen.queryByText("Transfer in 5s")).toBeNull();
    update({ input_control: { revision: 3, pending: { ...pending, by_client: true, deadline_ms: performance.now() + 1800 } } });
    expect(screen.getByText("Transfer in 2s")).toBeTruthy();
    fireEvent.click(button("Cancel request"));
    expect(on_toggle_input).toHaveBeenLastCalledWith("cancel");
    update({ input_control: { revision: 3, pending } });
    expect(command().enabled).toBe(false);
    expect(button("Take input").disabled).toBe(true);
    update({ input_control: { revision: 3, outcome: "owner_active" } });
    expect(screen.getByText("The current writer is typing.")).toBeTruthy();
  });

  it.each([
    { pane: "primary", title: "Take input", progress: "Requesting input…" },
    { pane: "secondary", title: "Release input", progress: "Releasing input…" },
  ])("returns to the $pane while its input request is still pending", async ({ pane, title, progress }) => {
    const { command, update, on_toggle_input, inputs } = await mount();
    const primary = pane === "primary";
    const input = inputs[primary ? 0 : 1];
    const toggle = primary ? on_toggle_input : mocks.toggle_input;
    let finish!: () => void;
    toggle.mockReturnValueOnce(new Promise<void>((resolve) => { finish = resolve; }));
    act(() => input.focus());
    const action = command();
    expect(action).toMatchObject({ enabled: true, title, focusTerminalAfterRun: false });
    const control = button(title);
    act(() => control.focus());
    fireEvent.click(control);
    const pending = { status: "pending", acquire: primary } as const;
    if (!primary) mocks.attachment_state = { ...secondary, input_lease_request: pending };
    update(primary ? { input_request: pending } : {});
    const waiting = button(progress);
    expect(waiting.disabled).toBe(true);
    expect(waiting.getAttribute("aria-busy")).toBe("true");
    expect(command()).toMatchObject({ enabled: false, title: progress });
    await nextFrame();
    expect(document.activeElement).toBe(input);
    act(() => { void action.run(); });
    expect(toggle).toHaveBeenCalledOnce();
    expect(primary ? mocks.toggle_input : on_toggle_input).not.toHaveBeenCalled();

    const outside = button("Outside");
    act(() => outside.focus());
    await act(async () => finish());
    if (!primary) mocks.attachment_state = { ...secondary, input_lease: { held: false, owned_by_client: false } };
    update({ input_owned: primary });
    await nextFrame();
    expect(document.activeElement).toBe(outside);
    expect(command()).toMatchObject({ enabled: true, title: primary ? "Release input" : "Take input" });
  });

  it("can use the live primary before its initial layout arrives", () => {
    mocks.request.mockReturnValueOnce(new Promise(() => {}));
    const on_toggle_input = vi.fn();
    render(<SessionViewSurface {...props()} on_toggle_input={on_toggle_input} />);
    fireEvent.click(button("Take input"));
    expect(on_toggle_input).toHaveBeenCalledOnce();
  });

  it("respects focus moved before the input button's return frame", async () => {
    const { on_toggle_input } = await mount();
    const control = button("Take input");
    const outside = button("Outside");
    act(() => control.focus());
    fireEvent.click(control);
    act(() => outside.focus());
    await nextFrame();
    expect(document.activeElement).toBe(outside);
    expect(on_toggle_input).toHaveBeenCalledOnce();
  });

  it("allows retry on either pane after input is denied", async () => {
    const { command, inputs, update } = await mount();
    const denied = { status: "denied" } as const;
    mocks.attachment_state = {
      ...secondary, input_lease: { held: true, owned_by_client: false }, input_lease_request: denied,
    };
    update({ input_request: denied });
    for (const input of inputs) {
      act(() => input.focus());
      expect(button("Input in use. Request input").disabled).toBe(false);
      expect(command().enabled).toBe(true);
    }
  });

  it.each(["primary", "secondary"])("keeps the live sibling's palette action after the %s exits", async (ended) => {
    const { command, update, on_toggle_input, inputs } = await mount();
    const primary = ended === "primary";
    const [exited, live] = primary ? inputs : [inputs[1], inputs[0]];
    if (!primary) mocks.attachment_state = { ...secondary, phase: "ended" };
    const phase = primary ? "ended" : "attached";
    update({ phase });
    act(() => exited.focus());
    expect(command().enabled).toBe(false);
    expect(screen.queryByRole("button", { name: /^(Take|Release) input$/ })).toBeNull();
    expect(button("Close").disabled).toBe(false);
    act(() => live.focus());
    act(() => button("Outside").focus());
    update({ phase, input_enabled: false, shortcuts_enabled: false });
    expect(command()).toMatchObject({ enabled: true, title: primary ? "Release input" : "Take input" });
    act(() => { void command().run(); });
    update({ phase });
    await nextFrame();
    expect(document.activeElement).toBe(live);
    expect(primary ? mocks.toggle_input : on_toggle_input).toHaveBeenCalledOnce();
    expect(primary ? on_toggle_input : mocks.toggle_input).not.toHaveBeenCalled();
  });

  it.each([
    { reason: "disconnecting", change: { phase: "disconnected" } },
    { reason: "replacing the attachment", change: { session: { ...session, terminal_id: "b", view_id: "other" } } },
  ] as const)("targets the zoomed pane and disables input after $reason", async ({ change }) => {
    const { command, update, on_toggle_input, inputs } = await mount();
    act(() => inputs[0].focus());
    act(() => publishSessionView({ session, attachment_id: "primary-owner",
      view: { ...split, revision: "2", zoomed_terminal_id: "b" } }));
    const action = command();
    expect(action).toMatchObject({ enabled: true, title: "Release input" });
    act(() => { void action.run(); });
    expect(mocks.toggle_input).toHaveBeenCalledOnce();
    mocks.attachment_state = { ...secondary, ...change };
    update();
    expect(command().enabled).toBe(false);
    act(() => { void action.run(); });
    expect(mocks.toggle_input).toHaveBeenCalledOnce();
    expect(on_toggle_input).not.toHaveBeenCalled();
    expect(mocks.reconnect).not.toHaveBeenCalled();
  });

  it.each([
    { reason: "blocked", change: { input_blocked: true, input_enabled: false } },
    { reason: "hidden", change: { pane_visible: false } },
    { reason: "detached", change: { phase: "idle" } },
    { reason: "another tab selected", change: { selected_session_key: "other" } },
  ] as const)("ignores a previously available command when $reason", async ({ change }) => {
    const { command, update, on_toggle_input } = await mount();
    const action = command();
    expect(action.enabled).toBe(true);
    update(change);
    expect(command().enabled).toBe(false);
    act(() => { void action.run(); });
    expect(on_toggle_input).not.toHaveBeenCalled();
    expect(mocks.toggle_input).not.toHaveBeenCalled();
  });
});

describe("focused pane reporting", () => {
  const primary = {
    shell_type: "zsh", cwd: "/work/source", cwd_display: "~/source", running_command: null,
    prompt_phase: "at_prompt", tui_hint: "inline", revision: "1", observed_sequence: "1",
  } as const;
  const build = {
    ...primary, cwd: "/work/build output", cwd_display: "~/build output",
    prompt_phase: "running", running_command: "cargo check",
  } as const;
  const secondary: AttachmentViewState = {
    ...initialAttachmentState(), phase: "attached", session: { ...session, terminal_id: "b" },
    shell_state: build,
  };
  const owner = { session_key: sessionKey(session), view_id: session.view_id };
  const first = { ...owner, terminal_id: "a", shell_state: primary };
  const second = { ...owner, terminal_id: "b", shell_state: build, secondary: {
    phase: "attached", size: session.terminal_size, input_lease: secondary.input_lease,
    history_gap: false, history_loading: false,
  } };

  async function mount() {
    mocks.request.mockResolvedValue(split);
    mocks.attachment_state = secondary;
    const report = vi.fn();
    const actions = { ...props(), shell_state: primary, on_focused_pane: report };
    const mounted = render(<SessionViewSurface {...actions} />);
    await waitFor(() => expect(mocks.connect).toHaveBeenCalledOnce());
    const focusSecond = () => act(() => screen.getAllByLabelText("Terminal input")[1].focus());
    return { ...mounted, actions, report, focusSecond };
  }

  it("shows the focused pane's retained result and inherited approval request in Pane actions", async () => {
    mocks.request.mockResolvedValue(split);
    const records = [
      { app: "deploy", state: "working" as const },
      { id: "publish", state: "blocked" as const, kind: "permission" as const, title: "Publish" },
    ];
    mocks.attachment_state = { ...secondary, shell_state: { ...build, program_status: { records, completion_count: 0 } } };
    const report = { state: "error" as const, app: "codex", message: "\u202eTask failed\u200b" };
    const shell_state = { ...primary, program_status: { records: [report], completion_count: 1 } };
    render(<SessionViewSurface {...props()} shell_state={shell_state} />);
    await waitFor(() => expect(screen.getAllByLabelText("Terminal input")).toHaveLength(2));
    const menu = () => fireEvent.click(screen.getByRole("button", { name: "Pane actions" }), { detail: 1 });
    menu();
    expect(screen.getByText("Codex failed · Task failed").tagName).toBe("BDI");
    menu();
    act(() => screen.getAllByLabelText("Terminal input")[1].focus());
    menu();
    expect(screen.getByText("deploy needs approval · Publish").tagName).toBe("BDI");
    expect(screen.queryByText(/Task failed/)).toBeNull();
  });

  it("keeps the pane picker labels local to each attached shell without changing focus", async () => {
    mocks.request.mockResolvedValue({ ...split, terminals: split.terminals.map((item) => ({ ...item, name: "Shell" })) });
    mocks.attachment_state = secondary;
    const actions = { ...props(), shell_state: primary, on_focused_pane: vi.fn() };
    const { rerender } = render(<PickerSurface {...actions} />);
    await waitFor(() => expect(mocks.connect).toHaveBeenCalledOnce());
    const first_input = screen.getAllByLabelText("Terminal input")[0];
    act(() => first_input.focus());
    mocks.request.mockClear();
    fireEvent.click(paneAction("Select pane"));
    const dialog = await screen.findByRole("dialog", { name: "Select pane" });
    const [left, right] = dialog.querySelectorAll<HTMLButtonElement>(".pane-picker-option");
    expect(left.textContent).toContain("~/source");
    expect(left.textContent).not.toContain("cargo check");
    expect(right.textContent).toContain("cargo check");
    expect(right.textContent).toContain("~/build output");
    expect(right.textContent).not.toContain("~/source");
    expect(document.activeElement).toBe(left);
    fireEvent.keyDown(left, { key: "ArrowRight" });
    mocks.attachment_state = { ...secondary, shell_state: { ...build, running_command: "cargo test" } };
    rerender(<PickerSurface {...actions} />);
    expect(right.textContent).toContain("cargo test");
    expect(document.activeElement).toBe(right);
    mocks.attachment_state = { ...secondary, session: { ...secondary.session!, view_id: "other" } };
    rerender(<PickerSurface {...actions} />);
    expect(right.textContent).not.toMatch(/cargo|~\//);
    expect(left.textContent).toContain("~/source");
    expect(actions.on_focused_pane).toHaveBeenLastCalledWith(first);
    fireEvent.keyDown(right, { key: "Escape" });
    await waitFor(() => expect(document.activeElement).toBe(first_input));
    expect(mocks.request).not.toHaveBeenCalled();
    expect(mocks.connect).toHaveBeenCalledOnce();
    expect(mocks.input).not.toHaveBeenCalled();
  });

  it("follows local focus, live directory changes and shared zoom without promoting a pane", async () => {
    const { report, actions, focusSecond, rerender } = await mount();
    expect(report).toHaveBeenLastCalledWith(first);
    focusSecond();
    expect(report).toHaveBeenLastCalledWith(second);
    const logs = { ...primary, cwd: "/work/logs", cwd_display: "~/logs" };
    mocks.attachment_state = { ...secondary, shell_state: logs };
    rerender(<SessionViewSurface {...actions} />);
    expect(report).toHaveBeenLastCalledWith({ ...second, shell_state: logs });
    act(() => publishSessionView({ session, attachment_id: "primary-owner",
      view: { ...split, revision: "2", zoomed_terminal_id: "a" } }));
    expect(report).toHaveBeenLastCalledWith(first);
    expect(actions.on_select_terminal).not.toHaveBeenCalled();
    expect(mocks.connect).toHaveBeenCalledOnce();
  });

  it("limits the retained folder to an exited pane with matching attachment ownership", async () => {
    const { report, actions, focusSecond, rerender } = await mount();
    focusSecond();
    mocks.attachment_state = { ...secondary, phase: "ended" };
    rerender(<SessionViewSurface {...actions} />);
    expect(report).toHaveBeenLastCalledWith(expect.objectContaining({ terminal_id: "b", shell_state: null, exited_shell: build }));
    mocks.attachment_state = { ...secondary, phase: "ended", session: { ...secondary.session!, view_id: "old" } };
    rerender(<SessionViewSurface {...actions} />);
    expect(report).toHaveBeenLastCalledWith(expect.objectContaining({
      terminal_id: "b", view_id: session.view_id, shell_state: null, exited_shell: null,
      secondary: expect.objectContaining({ phase: "ended" }),
    }));
    act(() => screen.getAllByLabelText("Terminal input")[0].focus());
    rerender(<SessionViewSurface {...actions} phase="ended" />);
    expect(report).toHaveBeenLastCalledWith(expect.objectContaining({ terminal_id: "a", shell_state: null, exited_shell: primary }));
  });

  it("distinguishes a missing split from an exit and rejects folders from a previous view", async () => {
    const { report, actions, focusSecond, rerender } = await mount();
    focusSecond();
    mocks.attachment_state = { ...secondary, phase: "error", error_code: "session_not_found" };
    rerender(<SessionViewSurface {...actions} />);
    expect(report).toHaveBeenLastCalledWith(expect.objectContaining({
      terminal_id: "b", shell_state: null, exited_shell: build,
      secondary: expect.objectContaining({ phase: "ended", missing: true }),
    }));
    mocks.attachment_state = { ...secondary, phase: "ended" };
    rerender(<SessionViewSurface {...actions} />);
    expect(report).toHaveBeenLastCalledWith(expect.objectContaining({
      secondary: expect.objectContaining({ phase: "ended", missing: false }),
    }));
    mocks.attachment_state = { ...secondary, phase: "disconnected", error_code: "session_not_found",
      session: { ...secondary.session!, view_id: "old" } };
    rerender(<SessionViewSurface {...actions} />);
    expect(report).toHaveBeenLastCalledWith(expect.objectContaining({
      terminal_id: "b", view_id: session.view_id, shell_state: null, exited_shell: null,
      secondary: expect.objectContaining({ phase: "ended", missing: true }),
    }));
  });

  it.each([
    { phase: "ended", ended_message: "Process exited" },
    { phase: "error", ended_message: "Terminal no longer exists" },
  ] as const)("restores the surviving pane's folder without refreshing a retained primary ($phase)", async (retained) => {
    const { report, actions, focusSecond, rerender } = await mount();
    focusSecond();
    rerender(<SessionViewSurface {...actions} {...retained} />);
    expect(report).toHaveBeenLastCalledWith(second);
    rerender(<SessionViewSurface {...actions} session={null} phase="idle" pane_visible={false} />);
    expect(report).toHaveBeenLastCalledWith(null);
    mocks.request.mockClear();
    rerender(<SessionViewSurface {...actions} {...retained} />);
    expect(report).toHaveBeenLastCalledWith(second);
    act(() => screen.getAllByLabelText("Terminal input")[0].focus());
    expect(report).toHaveBeenLastCalledWith(expect.objectContaining({ terminal_id: "a", exited_shell: primary }));
    expect(mocks.request).not.toHaveBeenCalled();
    expect(mocks.connect).toHaveBeenCalledOnce();
    expect(actions.on_select_terminal).not.toHaveBeenCalled();
    rerender(<SessionViewSurface {...actions} {...retained} session={{ ...session, view_id: "replacement" }} />);
    expect(report).toHaveBeenLastCalledWith(null);
  });

  it("reports a foreground process starting and stopping without a prompt or folder change", async () => {
    const { report, actions, focusSecond, rerender } = await mount();
    focusSecond();
    for (const foreground_process_name of [null, "sleep", null]) {
      const shell_state = { ...build, prompt_phase: "unknown" as const, running_command: null, foreground_process_name };
      mocks.attachment_state = { ...secondary, shell_state };
      rerender(<SessionViewSurface {...actions} />);
      expect(report).toHaveBeenLastCalledWith({ ...second, shell_state });
    }
  });

  it("reports a new command in the same folder and ignores revision-only updates", async () => {
    const { report, actions, focusSecond, rerender } = await mount();
    focusSecond();
    expect(report).toHaveBeenLastCalledWith(second);
    const running = { ...build, running_command: "cargo test" };
    mocks.attachment_state = { ...secondary, shell_state: running };
    rerender(<SessionViewSurface {...actions} />);
    expect(report).toHaveBeenLastCalledWith({ ...second, shell_state: running });
    report.mockClear();
    mocks.attachment_state = { ...secondary, shell_state: { ...running, revision: "2" } };
    rerender(<SessionViewSurface {...actions} />);
    expect(report).not.toHaveBeenCalled();
  });

  it("refreshes input ownership and geometry without waiting for a new command", async () => {
    const { report, actions, focusSecond, rerender } = await mount();
    focusSecond();
    const size = { ...session.terminal_size, columns: 32 };
    const input_lease = { held: true, owned_by_client: true };
    mocks.attachment_state = { ...secondary, input_lease, history_gap: true,
      session: { ...secondary.session!, terminal_size: size } };
    rerender(<SessionViewSurface {...actions} />);
    expect(report).toHaveBeenLastCalledWith({ ...second, secondary: {
      ...second.secondary, size, input_lease, history_gap: true,
    } });
  });

  it("reports the primary command without a working directory when focus returns", async () => {
    const { report, actions, focusSecond, rerender } = await mount();
    focusSecond();
    const running = { ...build, cwd: null, cwd_display: null, running_command: "make test" };
    rerender(<SessionViewSurface {...actions} shell_state={running} />);
    expect(report).toHaveBeenLastCalledWith(second);
    act(() => screen.getAllByLabelText("Terminal input")[0].focus());
    expect(report).toHaveBeenLastCalledWith({ ...first, shell_state: running });
  });

  it.each([
    { reason: "missing shell state", change: { shell_state: null } },
    { reason: "disconnected", change: { phase: "disconnected" } },
    { reason: "another terminal", change: { session } },
    { reason: "another session", change: { session: { ...session, session_id: "other", terminal_id: "b" } } },
    { reason: "another layout", change: { session: { ...session, view_id: "replaced", terminal_id: "b" } } },
  ] as const)("keeps pane identity without stale secondary shell state ($reason)", async ({ change }) => {
    const { report, actions, focusSecond, rerender } = await mount();
    focusSecond();
    expect(report).toHaveBeenLastCalledWith(second);
    mocks.attachment_state = { ...secondary, ...change };
    rerender(<SessionViewSurface {...actions} />);
    expect(report).toHaveBeenLastCalledWith(expect.objectContaining({ ...owner, terminal_id: "b", shell_state: null }));
  });

  it.each([
    { reason: "hidden split", change: { pane_visible: false }, split_focus: true },
    { reason: "another tab selected", change: { selected_session_key: sessionKey({ ...session, session_id: "other" }) }, split_focus: true },
    { reason: "primary disconnected", change: { phase: "disconnected" }, split_focus: false },
    { reason: "layout replaced", change: { session: { ...session, view_id: "new" } }, split_focus: true },
  ] as const)("clears the report when pane focus is unavailable ($reason)", async ({ change, split_focus }) => {
    const { report, actions, rerender, focusSecond } = await mount();
    if (split_focus) focusSecond();
    expect(report).toHaveBeenLastCalledWith(split_focus ? second : first);
    rerender(<SessionViewSurface {...actions} {...change} />);
    expect(report).toHaveBeenLastCalledWith(null);
  });
});

describe("local pane selection", () => {
  it("offers only reachable directions and follows the live pane geometry without changing a shared layout", async () => {
    const acquire = observeLayout();
    mocks.request.mockResolvedValue(split);
    const { on_pane_commands, previous } = trackPreviousPane();
    const actions = { ...props(), on_pane_commands };
    const commands = () => on_pane_commands.mock.lastCall![0].filter((command) => command.id.startsWith("pane.focus_"));
    const available = () => searchCommands(commands(), "").map((command) => command.id);
    const mounted = render(<SessionViewSurface {...actions} />);
    await waitFor(() => expect(available()).toEqual([COMMAND_IDS.focusPaneRight]));
    expect(commands()).toHaveLength(4);
    const [first, second] = screen.getAllByLabelText("Terminal input");
    const reveal = vi.fn();
    second.closest(".view-pane")!.scrollIntoView = reveal;
    const right = commands().find((item) => item.id === COMMAND_IDS.focusPaneRight)!;
    expect(right).toMatchObject({ enabled: true, repeatable: true, focusTerminalAfterRun: false });
    act(() => first.focus());
    mounted.rerender(<SessionViewSurface {...actions} phase="disconnected" />);
    mocks.request.mockClear();
    act(() => { void right.run(); });
    await waitFor(() => expect(document.activeElement).toBe(second));
    expect(reveal).toHaveBeenCalledWith({ block: "nearest", inline: "nearest" });
    expect(available()).toEqual([COMMAND_IDS.focusPaneLeft]);
    expect(previous().enabled).toBe(true);
    act(() => { void previous().run(); });
    await waitFor(() => expect(document.activeElement).toBe(first));
    mounted.rerender(<SessionViewSurface {...actions} phase="disconnected" pane_visible={false} />);
    expect(commands().every((item) => item.settingsOnly && !item.enabled)).toBe(true);
    expect(available()).toEqual([]);
    act(() => { void right.run(); });
    await act(async () => { await new Promise(requestAnimationFrame); });
    expect(document.activeElement).toBe(first);
    expect(mocks.request).not.toHaveBeenCalled();
    expect(mocks.input).not.toHaveBeenCalled();
    expect(acquire).not.toHaveBeenCalled();
    expect(mocks.zoom).not.toHaveBeenCalled();
    expect(mocks.reconnect).not.toHaveBeenCalled();
    expect(mocks.detach).not.toHaveBeenCalled();
  });

  it("does not steal focus from a newer selection after a prefix arrow", async () => {
    mocks.request.mockResolvedValue(split);
    render(<><button>Another control</button><SessionViewSurface {...props()}
      prefix_settings={{ document: { schema_version: 1, overrides: [] }, bindings: new Map(), platform: "other" }} /></>);
    await waitFor(() => expect(screen.getAllByLabelText("Terminal input")).toHaveLength(2));
    const [first] = screen.getAllByLabelText("Terminal input");
    act(() => first.focus());
    fireEvent.keyDown(first, { key: "b", code: "KeyB", ctrlKey: true });
    fireEvent.keyDown(first, { key: "ArrowRight", code: "ArrowRight" });
    const control = screen.getByRole("button", { name: "Another control" });
    act(() => control.focus());
    await act(async () => { await new Promise(requestAnimationFrame); });
    expect(document.activeElement).toBe(control);
    expect(first.closest<HTMLElement>(".view-pane")?.dataset.active).toBe("true");
  });

  it("lets the active prefix consume Alt+Arrow before a matching direct shortcut", async () => {
    mocks.request.mockResolvedValue(split);
    const execute = vi.fn();
    const binding = { code: "ArrowRight", alt: true, primary: false };
    function BoundSplit() {
      useCommandShortcuts([{ id: COMMAND_IDS.focusPaneRight, title: "Focus right", category: "Pane",
        keybinding: binding, repeatable: true, enabled: true, run: vi.fn() }], "other", execute);
      return <SessionViewSurface {...props()}
        prefix_settings={{ document: { schema_version: 1, overrides: [] }, bindings: new Map(), platform: "other" }} />;
    }
    render(<BoundSplit />);
    await waitFor(() => expect(screen.getAllByLabelText("Terminal input")).toHaveLength(2));
    const [first] = screen.getAllByLabelText("Terminal input");
    act(() => first.focus());
    const arrow = { key: "ArrowRight", code: "ArrowRight", altKey: true };
    fireEvent.keyDown(first, { key: "b", code: "KeyB", ctrlKey: true });
    fireEvent.keyDown(first, arrow);
    await waitFor(() => expect(mocks.resize).toHaveBeenCalledWith("a", "right", 5, expect.any(String)));
    fireEvent.keyDown(first, { ...arrow, repeat: true });
    expect(execute).not.toHaveBeenCalled();
    await waitFor(() => expect(mocks.resize).toHaveBeenCalledTimes(2));
    fireEvent.keyUp(first, arrow);
    expect(execute).not.toHaveBeenCalled();
    fireEvent.keyDown(first, arrow);
    expect(execute).toHaveBeenCalledOnce();
  });

  it("lets an observer toggle the two most recent panes from the menu, prefix and palette even offline", async () => {
    const acquire = observeLayout();
    mocks.request.mockResolvedValue(three);
    const { on_pane_commands, previous } = trackPreviousPane();
    const actions = { ...props(), on_pane_commands };
    const surface = (phase: "attached" | "disconnected", pane_visible = true) =>
      <SessionViewSurface {...actions} phase={phase} pane_visible={pane_visible}
        prefix_settings={{ document: { schema_version: 1, overrides: [] }, bindings: new Map(), platform: "other" }} />;
    const mounted = render(surface("attached"));
    await waitFor(() => expect(screen.getAllByLabelText("Terminal input")).toHaveLength(3));
    const [first, middle, last] = screen.getAllByLabelText("Terminal input");
    expect(previous()).toMatchObject({ title: "Previous pane", enabled: false });
    act(() => middle.focus());
    act(() => first.focus());
    act(() => last.focus());
    expect(previous().enabled).toBe(true);
    mocks.request.mockClear();
    fireEvent.click(paneAction("Previous pane"));
    await waitFor(() => expect(document.activeElement).toBe(first));

    mounted.rerender(surface("disconnected", false));
    expect(previous().enabled).toBe(false);
    mounted.rerender(surface("disconnected"));
    expect(previous().enabled).toBe(true);
    fireEvent.keyDown(first, { key: "b", code: "KeyB", ctrlKey: true });
    fireEvent.keyDown(first, { key: "l", code: "KeyL" });
    await waitFor(() => expect(document.activeElement).toBe(last));
    act(() => { last.blur(); void previous().run(); });
    await waitFor(() => expect(document.activeElement).toBe(first));
    expect(actions.on_select_terminal).not.toHaveBeenCalled();
    expect(actions.onInput).not.toHaveBeenCalled();
    expect(mocks.input).not.toHaveBeenCalled();
    expect(acquire).not.toHaveBeenCalled();
    expect(mocks.request).not.toHaveBeenCalled();
    expect(mocks.zoom).not.toHaveBeenCalled();
    expect(mocks.reconnect).not.toHaveBeenCalled();
    expect(mocks.detach).not.toHaveBeenCalled();
  });

  it.each(["R", null])("respects the retained split's folder and New Tab binding (%s)", async (key) => {
    mocks.request.mockResolvedValue(split);
    mocks.attachment_state = { ...initialAttachmentState(), session: { ...session, terminal_id: "b" }, phase: "ended" };
    const dispatcher = new CommandDispatcher();
    const run = vi.fn();
    const command = { id: COMMAND_IDS.newTab, category: "Terminal", title: "New Tab", enabled: true, run };
    const actions = { ...props(), on_dismiss: vi.fn() };
    render(<CommandProvider value={{ dispatcher, keybinding: () => undefined }}>
      <SessionViewSurface {...actions} prefix_settings={{ platform: "other", bindings: new Map(),
        document: { schema_version: 1, overrides: [], prefix: { key: "Ctrl+B", bindings: [
          { command_id: COMMAND_IDS.newTab, key },
        ] } } }} />
    </CommandProvider>);
    await waitFor(() => expect(screen.getAllByLabelText("Terminal input")).toHaveLength(2));
    const second = screen.getAllByLabelText("Terminal input")[1];
    act(() => second.focus());
    const prefix = () => fireEvent.keyDown(second, { key: "b", code: "KeyB", ctrlKey: true });
    const review = () => screen.queryByText("New shell in last folder…");
    const press = () => fireEvent.keyDown(second, { key: "r", code: "KeyR" });
    prefix();
    expect(review()).toBeNull();
    press();
    expect(run).not.toHaveBeenCalled();
    act(() => dispatcher.update([{ ...command, detail: "~/build" }], true, vi.fn()));
    prefix();
    if (key) expect(review()?.querySelector("kbd")?.textContent).toBe(key);
    else expect(review()).toBeNull();
    fireEvent.keyDown(second, { key: "c", code: "KeyC" });
    expect(run).not.toHaveBeenCalled();
    prefix();
    fireEvent.keyDown(second, { key: "?", code: "Slash", shiftKey: true });
    if (key) expect(review()?.querySelector("kbd")?.textContent).toBe(key);
    else expect(review()).toBeNull();
    press();
    if (key) expect(run).toHaveBeenCalledExactlyOnceWith({ pane: {
      session_key: sessionKey(session), view_id: split.view_id, terminal_id: "b", ended: true,
    } });
    else expect(run).not.toHaveBeenCalled();
    prefix();
    act(() => dispatcher.update([], true, vi.fn()));
    expect(review()).toBeNull();
    press();
    expect(run).toHaveBeenCalledTimes(key ? 1 : 0);
    expect(actions.onInput).not.toHaveBeenCalled();
    expect(mocks.input).not.toHaveBeenCalled();
    expect(actions.on_dismiss).not.toHaveBeenCalled();
  });

  it.each(["primary", "secondary"])("navigates both ways across an exited %s pane without changing the shared layout", async (ended) => {
    mocks.request.mockResolvedValue(split);
    const { on_pane_commands, previous } = trackPreviousPane();
    const command = (id: string) => on_pane_commands.mock.lastCall![0].find((item) => item.id === id)!;
    const actions = { ...props(), on_pane_commands, on_dismiss: vi.fn(),
      prefix_settings: { document: { schema_version: 1 as const, overrides: [] }, bindings: new Map(), platform: "other" as const } };
    const mounted = render(<PickerSurface {...actions} />);
    await waitFor(() => expect(screen.getAllByLabelText("Terminal input")).toHaveLength(2));
    const [first, second] = screen.getAllByLabelText("Terminal input");
    const [retained, live] = ended === "primary" ? [first, second] : [second, first];
    const toward = ended === "primary" ? "ArrowLeft" : "ArrowRight";
    const away = ended === "primary" ? "ArrowRight" : "ArrowLeft";
    if (ended === "secondary") {
      mocks.attachment_state = { ...initialAttachmentState(), session: { ...session, terminal_id: "b" }, phase: "ended" };
    }
    mounted.rerender(<PickerSurface {...actions} phase={ended === "primary" ? "ended" : "attached"} />);
    act(() => live.focus());
    mocks.request.mockClear();
    const prefix = { key: "b", code: "KeyB", ctrlKey: true };
    function press(input: HTMLElement, stroke: KeyboardEventInit) {
      fireEvent.keyDown(input, prefix);
      fireEvent.keyDown(input, stroke);
    }
    function tryLayoutChanges(input: HTMLElement, direction: string) {
      press(input, { key: "m", code: "KeyM" });
      fireEvent.keyDown(input, { key: direction, code: direction });
      fireEvent.keyDown(input, { key: "Escape", code: "Escape" });
      press(input, { key: "!", code: "Digit1", shiftKey: true });
      press(input, { key: "z", code: "KeyZ" });
      press(input, { key: direction, code: direction, ctrlKey: true });
      press(input, { key: "v", code: "KeyV" });
    }
    press(live, { key: toward, code: toward });
    await waitFor(() => expect(document.activeElement).toBe(retained));
    expect(screen.getByRole("button", { name: "Close" })).toBeTruthy();
    expect(previous().enabled).toBe(true);
    expect(command("pane.zoom").enabled).toBe(false);
    tryLayoutChanges(retained, away);
    press(retained, prefix);
    press(retained, { key: "l", code: "KeyL" });
    await waitFor(() => expect(document.activeElement).toBe(live));
    expect(screen.queryByRole("button", { name: "Close" })).toBeNull();
    const direct = command(ended === "primary" ? COMMAND_IDS.focusPaneLeft : COMMAND_IDS.focusPaneRight);
    expect(direct.enabled).toBe(true);
    act(() => { void direct.run(); });
    await waitFor(() => expect(document.activeElement).toBe(retained));
    press(retained, { key: away, code: away });
    await waitFor(() => expect(document.activeElement).toBe(live));

    // Even the resize owner must not edit the retained layout via prefix shortcuts.
    tryLayoutChanges(live, toward);
    expect(mocks.request).not.toHaveBeenCalled();
    expect(mocks.resize).not.toHaveBeenCalled();
    expect(mocks.zoom).not.toHaveBeenCalled();
    expect(mocks.input).not.toHaveBeenCalled();
    expect(actions.onInput).not.toHaveBeenCalled();
    expect(actions.on_dismiss).not.toHaveBeenCalled();
    expect(mocks.detach).not.toHaveBeenCalled();
  });

  function mountPicker(view = split) {
    mocks.request.mockResolvedValue(view);
    const actions = { ...props(), on_view: vi.fn() };
    const commands = vi.fn<(commands: AppCommand[]) => void>();
    render(<PickerSurface {...actions} on_pane_commands={commands}
      prefix_settings={{ document: { schema_version: 1, overrides: [] }, bindings: new Map(), platform: "other" }} />);
    const select = () => commands.mock.lastCall?.[0].find((command) => command.id === "pane.select");
    return { actions, select };
  }

  async function openZoomPicker() {
    const { actions, select } = mountPicker({ ...three, zoomed_terminal_id: "b" });
    await screen.findByRole("button", { name: "Restore panes" });
    const [, current, target] = screen.getAllByLabelText("Terminal input");
    await waitFor(() => expect(document.activeElement).toBe(current));
    expect(select()?.enabled).toBe(false);
    fireEvent.click(paneAction("Switch zoomed pane…"));
    const dialog = await screen.findByRole("dialog", { name: "Switch zoomed pane" });
    return { actions, current, target, dialog };
  }

  it.each(["click", "number"])("switches zoom directly by %s only after the owner confirms the chosen pane", async (method) => {
    mocks.zoom.mockResolvedValueOnce(undefined);
    const { actions, current, target, dialog } = await openZoomPicker();
    expect(dialog.matches(".pane-picker.is-list")).toBe(true);
    expect(within(dialog).getByText("Everyone sharing this session will see the pane you choose.")).toBeTruthy();
    const choices = dialog.querySelectorAll<HTMLButtonElement>(".pane-picker-option");
    expect(choices).toHaveLength(3);
    expect(choices[1].getAttribute("aria-current")).toBe("true");
    expect(choices[1].textContent).toContain("80 × 24");
    expect(choices[2].textContent).toContain("19 × 24");
    for (const send of mocks.mounted_inputs) send(new Uint8Array([51]));
    if (method === "click") fireEvent.click(choices[2]);
    else fireEvent.keyDown(choices[1], { key: "3", code: "Digit3" });
    expect(dialog.isConnected).toBe(false);
    expect(mocks.zoom).toHaveBeenCalledExactlyOnceWith("c");
    await waitFor(() => expect(document.activeElement).toBe(current));
    expect(current.closest(".view-pane")?.getAttribute("data-active")).toBe("true");
    expect(target.closest<HTMLElement>(".view-pane")?.style.visibility).toBe("hidden");
    expect(actions.onInput).not.toHaveBeenCalled();
    expect(mocks.input).not.toHaveBeenCalled();

    act(() => publishSessionView({ session, attachment_id: "primary-owner",
      view: { ...three, revision: "2", zoomed_terminal_id: "c" } }));
    await waitFor(() => expect(document.activeElement).toBe(target));
    expect(current.closest<HTMLElement>(".view-pane")?.style.visibility).toBe("hidden");
    expect(mocks.zoom).toHaveBeenCalledExactlyOnceWith("c");
    expect(mocks.unmount).not.toHaveBeenCalled();
  });

  it.each(["Escape", "reselect"])("keeps shared zoom unchanged on %s", async (action) => {
    const { current, dialog } = await openZoomPicker();
    const selected = within(dialog).getByRole("button", { current: true });
    if (action === "Escape") fireEvent.keyDown(selected, { key: "Escape" });
    else fireEvent.click(selected);
    await waitFor(() => expect(document.activeElement).toBe(current));
    expect(dialog.isConnected).toBe(false);
    expect(mocks.zoom).not.toHaveBeenCalled();
    expect(mocks.input).not.toHaveBeenCalled();
  });

  it.each(["ownership", "zoom"])("dismisses the zoom picker when shared %s changes", async (change) => {
    let owned = true;
    const acquire = observeLayout(true, () => owned);
    const { dialog } = await openZoomPicker();
    if (change === "ownership") act(() => { owned = false; publishLayoutOwnerChange(); });
    else act(() => publishSessionView({ session, attachment_id: "observer",
      view: { ...three, revision: "2", zoomed_terminal_id: "a" } }));
    await waitFor(() => expect(dialog.isConnected).toBe(false));
    if (!owned) {
      fireEvent.click(screen.getByRole("button", { name: "Pane actions" }));
      expect(screen.queryByRole<HTMLButtonElement>("button", { name: "Switch zoomed pane…" })?.disabled).not.toBe(false);
    }
    expect(acquire).not.toHaveBeenCalled();
    expect(mocks.zoom).not.toHaveBeenCalled();
  });

  it("lets an observer select a split with Ctrl+B q and a number without sending input or changing the layout", async () => {
    const acquire = observeLayout();
    mocks.attachment_state = { ...initialAttachmentState(), phase: "attached" };
    const { actions, select } = mountPicker();
    await waitFor(() => expect(mocks.connect).toHaveBeenCalledOnce());
    const [first, second] = screen.getAllByLabelText("Terminal input");
    act(() => first.focus());
    expect(select()).toMatchObject({ title: "Select pane", enabled: true, focusTerminalAfterRun: false });
    mocks.request.mockClear();
    fireEvent.keyDown(first, { key: "b", code: "KeyB", ctrlKey: true });
    fireEvent.keyDown(first, { key: "q", code: "KeyQ" });
    const dialog = await screen.findByRole("dialog", { name: "Select pane" });
    const options = dialog.querySelectorAll<HTMLButtonElement>(".pane-picker-option");
    expect(options).toHaveLength(2);
    for (const input of mocks.mounted_inputs) input(new Uint8Array([50]));
    fireEvent.keyDown(options[0], { key: "2", code: "Digit2" });
    await waitFor(() => expect(document.activeElement).toBe(second));
    expect(screen.queryByRole("dialog", { name: "Select pane" })).toBeNull();
    expect(second.closest(".view-pane")?.getAttribute("data-active")).toBe("true");
    expect(actions.onInput).not.toHaveBeenCalled();
    expect(actions.on_select_terminal).not.toHaveBeenCalled();
    expect(mocks.input).not.toHaveBeenCalled();
    expect(mocks.request).not.toHaveBeenCalled();
    expect(mocks.zoom).not.toHaveBeenCalled();
    expect(mocks.resize).not.toHaveBeenCalled();
    expect(mocks.divider).not.toHaveBeenCalled();
    expect(acquire).not.toHaveBeenCalled();
    expect(mocks.connect).toHaveBeenCalledOnce();
    expect(mocks.detach).not.toHaveBeenCalled();
    expect(mocks.unmount).not.toHaveBeenCalled();
  });

  it.each(["Enter", "Escape"])("reveals the current split's clipped cursor only on explicit selection (picker %s)", async (key) => {
    const acquire = observeLayout();
    mountPicker();
    await waitFor(() => expect(screen.getAllByLabelText("Terminal input")).toHaveLength(2));
    const second = screen.getAllByLabelText("Terminal input")[1];
    act(() => second.focus());
    const pane = second.closest<HTMLElement>(".view-pane")!;
    const viewport = second.closest<HTMLElement>(".view-viewport")!;
    const frame = new DOMRect(0, 0, 160, 160);
    Object.defineProperties(viewport, {
      clientWidth: { value: frame.width }, clientHeight: { value: frame.height },
      scrollWidth: { value: 640 }, scrollHeight: { value: 384 },
    });
    viewport.getBoundingClientRect = () => frame;
    // The pane spans both edges on each axis, so revealing the pane alone leaves the cursor hidden.
    viewport.scrollLeft = 360;
    viewport.scrollTop = 48;
    pane.getBoundingClientRect = () => new DOMRect(328 - viewport.scrollLeft, -viewport.scrollTop, 312, 384);
    const cursor = () => new DOMRect(536 - viewport.scrollLeft, 256 - viewport.scrollTop, 8, 16);
    fireEvent.keyDown(second, { key: "b", code: "KeyB", ctrlKey: true });
    fireEvent.keyDown(second, { key: "q", code: "KeyQ" });
    const dialog = await screen.findByRole("dialog", { name: "Select pane" });
    const current = within(dialog).getByRole("button", { current: true });
    secondary_renderer.liveCursorRect.mockImplementation(cursor);
    try {
      fireEvent.keyDown(current, { key, code: key });
      await waitFor(() => expect(document.activeElement).toBe(second));
      fireEvent.keyUp(second, { key, code: key });
    } finally {
      secondary_renderer.liveCursorRect.mockReset();
    }
    expect(dialog.isConnected).toBe(false);
    if (key === "Escape") {
      expect(viewport.scrollLeft).toBe(360);
      expect(viewport.scrollTop).toBe(48);
    } else {
      expect(cursor().left).toBeGreaterThanOrEqual(frame.left);
      expect(cursor().right).toBeLessThanOrEqual(frame.right);
      expect(cursor().top).toBeGreaterThanOrEqual(frame.top);
      expect(cursor().bottom).toBeLessThanOrEqual(frame.bottom);
    }
    expect(secondary_renderer.jumpToLatestOutput).not.toHaveBeenCalled();
    expect(mocks.input).not.toHaveBeenCalled();
    expect(mocks.request).toHaveBeenCalledOnce();
    expect(mocks.zoom).not.toHaveBeenCalled();
    expect(mocks.resize).not.toHaveBeenCalled();
    expect(mocks.divider).not.toHaveBeenCalled();
    expect(acquire).not.toHaveBeenCalled();
  });

  it("returns to the original split on Escape after opening from Pane actions", async () => {
    mountPicker();
    await waitFor(() => expect(screen.getAllByLabelText("Terminal input")).toHaveLength(2));
    const second = screen.getAllByLabelText("Terminal input")[1];
    act(() => second.focus());
    const button = paneAction("Select pane");
    act(() => button.focus());
    fireEvent.click(button);
    const dialog = await screen.findByRole("dialog", { name: "Select pane" });
    const first = dialog.querySelector<HTMLButtonElement>(".pane-picker-option")!;
    act(() => first.focus());
    fireEvent.keyDown(first, { key: "Escape" });
    await waitFor(() => expect(document.activeElement).toBe(second));
    expect(dialog.isConnected).toBe(false);
    expect(mocks.input).not.toHaveBeenCalled();
  });

  it.each(["zoom", "removal"])("closes the picker on remote %s and re-enables terminal shortcuts", async (change) => {
    const { select } = mountPicker();
    await waitFor(() => expect(select()?.enabled).toBe(true));
    act(() => { void select()!.run(); });
    const dialog = await screen.findByRole("dialog", { name: "Select pane" });
    const view = change === "zoom" ? { ...split, revision: "2", zoomed_terminal_id: "a" } : { ...initial, revision: "2" };
    act(() => publishSessionView({ session, attachment_id: "primary-owner", view }));
    await waitFor(() => expect(dialog.isConnected).toBe(false));
    expect(select()?.enabled).toBe(change === "removal");
    const [first, second] = screen.getAllByLabelText("Terminal input");
    act(() => first.focus());
    fireEvent.keyDown(first, { key: "b", code: "KeyB", ctrlKey: true });
    expect(screen.getByText("Ctrl+B", { selector: "strong" })).toBeTruthy();
    if (change === "removal") {
      fireEvent.keyDown(first, { key: "q", code: "KeyQ" });
      const reopened = await screen.findByRole("dialog", { name: "Select pane" });
      fireEvent.keyDown(reopened, { key: "2", code: "Digit2" });
      await waitFor(() => expect(document.activeElement).toBe(second));
      expect(reopened.isConnected).toBe(false);
    }
    expect(mocks.zoom).not.toHaveBeenCalled();
    expect(mocks.detach).not.toHaveBeenCalled();
  });

  it("does not offer pane selection for a single terminal", async () => {
    const { actions, select } = mountPicker(initial);
    await waitFor(() => expect(actions.on_view).toHaveBeenCalledWith(session, initial));
    expect(select()?.enabled).toBe(false);
    fireEvent.click(screen.getByRole("button", { name: "Pane actions" }));
    expect(screen.queryByRole<HTMLButtonElement>("button", { name: "Select pane" })?.disabled).not.toBe(false);
  });
});

describe("pane focus across open sessions", () => {
  const other = { ...session, session_id: "other", view_id: "other-view" };
  const other_view = { ...split, session_id: other.session_id, view_id: other.view_id };
  const open_keys = new Set([sessionKey(session), sessionKey(other)]);
  const resume = (): PaneFocusRequest => ({ session_key: sessionKey(session), active_pane: true });

  async function pannableTabs() {
    const actions = { ...props(), on_view: vi.fn() };
    const surface = (active: SessionSummary, open_session_keys = open_keys, focus_request?: PaneFocusRequest) =>
      <SessionViewSurface {...actions} session={active} open_session_keys={open_session_keys} focus_request={focus_request} />;
    mocks.request.mockResolvedValue(split);
    const mounted = render(surface(session));
    await waitFor(() => expect(actions.on_view).toHaveBeenCalledWith(session, split));
    const [first, second] = screen.getAllByLabelText("Terminal input");
    const viewport = first.closest<HTMLElement>(".view-viewport")!;
    Object.defineProperties(viewport, {
      clientWidth: { value: 160 }, clientHeight: { value: 160 },
      scrollWidth: { value: 640 }, scrollHeight: { value: 384 },
    });
    viewport.getBoundingClientRect = () => new DOMRect(0, 0, 160, 160);
    const pan = (left: number, top: number) => {
      viewport.scrollLeft = left;
      viewport.scrollTop = top;
      fireEvent.scroll(viewport);
    };
    const position = () => [viewport.scrollLeft, viewport.scrollTop];
    const select = async (view: SessionView, target?: string) => {
      const active = { ...(view.session_id === session.session_id ? session : other), view_id: view.view_id };
      const session_key = sessionKey(active);
      mocks.request.mockResolvedValue(view);
      actions.on_view.mockClear();
      mounted.rerender(surface(active, open_keys, target ? { session_key, terminal_id: target } : { session_key, active_pane: true }));
      await waitFor(() => expect(actions.on_view).toHaveBeenCalledWith(active, view));
      await act(async () => new Promise<void>((resolve) => requestAnimationFrame(() => resolve())));
    };
    const closeFirst = () => mounted.rerender(surface(other, new Set([sessionKey(other)])));
    return { viewport, first, second, pan, position, select, closeFirst };
  }

  it("restores each oversized tab's own pan across repeated switches and layout refreshes", async () => {
    const { first, pan, position, select } = await pannableTabs();
    pan(120, 108);
    await select(other_view);
    expect(position()).toEqual([0, 0]);
    pan(42, 208);
    // Browser focus must not scroll a partly visible split back into full view.
    first.closest(".view-pane")!.scrollIntoView = () => pan(0, 0);
    await select({ ...split, revision: "2" });
    expect(position()).toEqual([120, 108]);
    await select(other_view);
    expect(position()).toEqual([42, 208]);
    expect(secondary_renderer.jumpToLatestOutput).not.toHaveBeenCalled();
    expect(mocks.resize).not.toHaveBeenCalled();
    expect(mocks.zoom).not.toHaveBeenCalled();
  });

  it("keeps the last pan when a smaller grid clamps the shared viewport before the next scroll event", async () => {
    const { viewport, pan, position, select } = await pannableTabs();
    pan(120, 108);
    // A browser can clamp the offsets as soon as the new grid is laid out.
    // Simulate the old DOM values already being gone when effects run.
    viewport.scrollLeft = 0;
    viewport.scrollTop = 0;
    await select({
      ...initial, session_id: other.session_id, view_id: other.view_id,
      canvas_size: { ...session.terminal_size, columns: 16, rows: 8 },
      panes: [{ ...initial.panes[0], columns: 16, rows: 8 }],
    });
    await select(split);
    expect(position()).toEqual([120, 108]);
  });

  it.each(["close", "view replacement"])("drops the old grid's pan on %s even when terminal IDs match", async (change) => {
    const { pan, position, select, closeFirst } = await pannableTabs();
    pan(120, 108);
    await select(other_view);
    pan(42, 208);
    const next = change === "close" ? split : { ...split, view_id: "replacement" };
    if (change === "close") closeFirst();
    else act(() => publishSessionView({ session, attachment_id: "primary-owner", view: next }));
    await select(next);
    expect(position()).toEqual([0, 0]);
    await select(other_view);
    expect(position()).toEqual([42, 208]);
  });

  it("reveals an explicit target on return even when the tab was panned to the opposite split", async () => {
    const { viewport, second, pan, select } = await pannableTabs();
    pan(32, 16);
    await select(other_view);
    const pane = second.closest<HTMLElement>(".view-pane")!;
    pane.getBoundingClientRect = () => new DOMRect(328 - viewport.scrollLeft, -viewport.scrollTop, 312, 384);
    const cursor = () => new DOMRect(536 - viewport.scrollLeft, 256 - viewport.scrollTop, 8, 16);
    secondary_renderer.liveCursorRect.mockImplementation(cursor);
    try {
      await select(split, "b");
      expect(document.activeElement).toBe(second);
      expect(cursor().left).toBeGreaterThanOrEqual(0);
      expect(cursor().right).toBeLessThanOrEqual(viewport.clientWidth);
      expect(cursor().top).toBeGreaterThanOrEqual(0);
      expect(cursor().bottom).toBeLessThanOrEqual(viewport.clientHeight);
    } finally {
      secondary_renderer.liveCursorRect.mockReset();
    }
  });

  async function switchAway(active_pane: "a" | "b" = "b") {
    const { on_pane_commands, previous } = trackPreviousPane();
    const actions = { ...props(), on_view: vi.fn(), on_pane_commands };
    mocks.request.mockImplementation(async (_target, action) => action.session_id === other.session_id ? other_view : split);
    const surface = (active: SessionSummary, focus_request?: PaneFocusRequest, open_session_keys = open_keys) => <>
      <button role="tab">Sessions</button>
      <SessionViewSurface {...actions} session={active} open_session_keys={open_session_keys} focus_request={focus_request} />
    </>;
    const mounted = render(surface(session));
    await waitFor(() => expect(mocks.connect).toHaveBeenCalledOnce());
    const [first, second] = screen.getAllByLabelText("Terminal input");
    const tab = screen.getByRole("tab");
    act(() => first.focus());
    act(() => second.focus());
    if (active_pane === "a") act(() => first.focus());
    act(() => tab.focus());
    mounted.rerender(surface(other));
    await waitFor(() => expect(actions.on_view).toHaveBeenCalledWith(other, other_view));
    // The two sessions deliberately reuse terminal IDs. Only the first selected b.
    expect(second.closest<HTMLElement>(".view-pane")?.hidden).toBe(true);
    expect(screen.getAllByLabelText("Terminal input")[0].closest(".view-pane")?.getAttribute("data-active")).toBe("true");
    function restore(focus_request?: PaneFocusRequest, view = split) {
      mocks.request.mockResolvedValue(view);
      mounted.rerender(surface({ ...session, view_id: view.view_id }, focus_request));
    }
    const close = () => mounted.rerender(surface(other, undefined, new Set([sessionKey(other)])));
    return { actions, tab, second, restore, close, previous };
  }

  it("streams all visible split panes and requests state only when their tab is hidden", async () => {
    const actions = { ...props(), on_view: vi.fn(), open_session_keys: open_keys };
    mocks.request.mockResolvedValue(split);
    const mounted = render(<SessionViewSurface {...actions} />);
    await waitFor(() => expect(mocks.connect).toHaveBeenCalledOnce());
    act(() => screen.getAllByLabelText("Terminal input")[0].focus());
    expect(mocks.delivery).toHaveBeenLastCalledWith("stream");
    const other_root = { ...initial, session_id: other.session_id, view_id: other.view_id };
    mocks.request.mockResolvedValue(other_root);
    mounted.rerender(<SessionViewSurface {...actions} session={other} />);
    await waitFor(() => expect(actions.on_view).toHaveBeenCalledWith(other, other_root));
    expect(mocks.delivery).toHaveBeenLastCalledWith("state");
    mocks.request.mockResolvedValue(split);
    mounted.rerender(<SessionViewSurface {...actions} />);
    await waitFor(() => expect(mocks.delivery).toHaveBeenLastCalledWith("stream"));
    expect(mocks.connect).toHaveBeenCalledOnce();
  });

  it("remembers the previous pane only in its own tab", async () => {
    const { second, previous, restore } = await switchAway();
    expect(previous().enabled).toBe(false);
    restore(resume());
    await waitFor(() => expect(document.activeElement).toBe(second));
    expect(previous().enabled).toBe(true);
    act(() => { void previous().run(); });
    await waitFor(() => expect(document.activeElement).toBe(screen.getAllByLabelText("Terminal input")[0]));
  });

  it("keeps an exited background split mounted for inspection until its own Close", async () => {
    const { tab, second, restore } = await switchAway();
    const surviving = { ...initial, revision: "2" };
    act(() => publishSessionView({ session, attachment_id: "primary-owner", view: surviving }));
    expect(document.activeElement).toBe(tab);
    expect(second.isConnected).toBe(true);
    expect(mocks.detach).not.toHaveBeenCalled();

    mocks.attachment_state = { ...initialAttachmentState(), session: { ...session, terminal_id: "b" }, phase: "ended" };
    restore(resume(), surviving);
    await waitFor(() => expect(document.activeElement).toBe(second));
    fireEvent.click(screen.getByRole("button", { name: "Close" }));
    await waitFor(() => expect(second.isConnected).toBe(false));
    await waitFor(() => expect(document.activeElement).toBe(screen.getByRole("textbox", { name: "Terminal input" })));
  });

  it("keeps the last exited split visible after dismissing its primary and switching tabs", async () => {
    const actions = { ...props(), on_dismiss: vi.fn(), on_view: vi.fn(), open_session_keys: open_keys };
    mocks.request.mockResolvedValue(split);
    const mounted = render(<SessionViewSurface {...actions} />);
    await waitFor(() => expect(screen.getAllByLabelText("Terminal input")).toHaveLength(2));
    const [primary, secondary] = screen.getAllByLabelText("Terminal input");
    act(() => primary.focus());
    mocks.attachment_state = { ...initialAttachmentState(), session: { ...session, terminal_id: "b" }, phase: "ended" };
    mounted.rerender(<SessionViewSurface {...actions} phase="ended" />);
    fireEvent.click(screen.getByRole("button", { name: "Close" }));
    await waitFor(() => expect(document.activeElement).toBe(secondary));

    const other_root = { ...initial, session_id: other.session_id, view_id: other.view_id };
    mocks.request.mockResolvedValue(other_root);
    mounted.rerender(<SessionViewSurface {...actions} session={other} />);
    await waitFor(() => expect(actions.on_view).toHaveBeenCalledWith(other, other_root));
    expect(secondary.closest<HTMLElement>(".view-pane")?.hidden).toBe(true);
    mocks.request.mockResolvedValue(null);
    mounted.rerender(<SessionViewSurface {...actions} phase="ended" focus_request={resume()} />);
    await waitFor(() => expect(document.activeElement).toBe(secondary));
    expect(screen.getByRole("textbox", { name: "Terminal input" })).toBe(secondary);
    expect(actions.on_select_terminal).not.toHaveBeenCalled();
    expect(actions.on_dismiss).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Close" }));
    await waitFor(() => expect(actions.on_dismiss).toHaveBeenCalledOnce());
  });

  it("forgets a previous pane removed and recreated in a background tab", async () => {
    const { previous, restore } = await switchAway("a");
    const recreated = { ...split, revision: "3" };
    act(() => {
      publishSessionView({ session, attachment_id: "primary-owner", view: { ...initial, revision: "2" } });
      publishSessionView({ session, attachment_id: "primary-owner", view: recreated });
    });
    restore(resume(), recreated);
    await waitFor(() => expect(document.activeElement).toBe(screen.getAllByLabelText("Terminal input")[0]));
    expect(previous().enabled).toBe(false);
  });

  it("resumes the original secondary pane across layout revisions without reattaching", async () => {
    const { actions, second, restore } = await switchAway();
    restore(resume(), { ...split, revision: "2" });
    await waitFor(() => expect(document.activeElement).toBe(second));
    expect(second.closest(".view-pane")?.getAttribute("data-active")).toBe("true");
    expect(actions.on_select_terminal).not.toHaveBeenCalled();
    expect(mocks.connect).toHaveBeenCalledTimes(2);
    expect(mocks.detach).not.toHaveBeenCalled();
    expect(mocks.zoom).not.toHaveBeenCalled();
  });

  it("keeps prefix input in a cached split when a background tab with the same terminal ID closes", async () => {
    const actions = props();
    mocks.request.mockImplementation(async (_target, action) => action.session_id === other.session_id ? other_view : split);
    const surface = (active: SessionSummary, open_session_keys = open_keys) =>
      <SessionViewSurface {...actions} session={active} open_session_keys={open_session_keys}
        prefix_settings={{ document: { schema_version: 1, overrides: [] }, bindings: new Map(), platform: "other" }} />;
    const mounted = render(surface(session));
    await waitFor(() => expect(mocks.connect).toHaveBeenCalledOnce());
    const second = screen.getAllByLabelText("Terminal input")[1];
    act(() => second.focus());
    mounted.rerender(surface(other));
    await waitFor(() => expect(mocks.connect).toHaveBeenCalledTimes(2));
    mounted.rerender(surface(session));
    mounted.rerender(surface(session, new Set([sessionKey(session)])));
    await waitFor(() => expect(mocks.detach).toHaveBeenCalledOnce());
    expect(screen.getAllByLabelText("Terminal input")[1]).toBe(second);
    act(() => second.focus());
    const prefix = { key: "b", code: "KeyB", ctrlKey: true };
    fireEvent.keyDown(second, prefix);
    fireEvent.keyDown(second, prefix);
    expect(mocks.input).toHaveBeenCalledExactlyOnceWith(new Uint8Array([2]));
    expect(actions.onInput).not.toHaveBeenCalled();
  });

  it("marks the remembered split active without taking keyboard focus from the tab strip", async () => {
    const { tab, second, restore } = await switchAway();
    restore();
    await act(async () => new Promise<void>((resolve) => requestAnimationFrame(() => resolve())));
    expect(document.activeElement).toBe(tab);
    expect(second.closest(".view-pane")?.getAttribute("data-active")).toBe("true");
  });

  it("respects newer tab focus while a pending resume waits for a refreshed layout", async () => {
    const { tab, second, restore } = await switchAway();
    act(() => tab.blur());
    const request = resume();
    restore(request);
    act(() => tab.focus());
    restore(request, { ...split, revision: "3" });
    await act(async () => new Promise<void>((resolve) => requestAnimationFrame(() => resolve())));
    expect(document.activeElement).toBe(tab);
    restore(resume());
    await waitFor(() => expect(document.activeElement).toBe(second));
  });

  it("honors an explicit notification target over the remembered split", async () => {
    const { second, restore } = await switchAway();
    restore({ session_key: sessionKey(session), terminal_id: "a" });
    await waitFor(() => expect(document.activeElement).toBe(screen.getAllByLabelText("Terminal input")[0]));
    expect(second.closest(".view-pane")?.getAttribute("data-active")).toBe("false");
    expect(mocks.zoom).not.toHaveBeenCalled();
  });

  it.each(["close", "view replacement"])("forgets a remembered terminal on %s even if its ID reappears", async (change) => {
    const { close, second, restore, previous } = await switchAway();
    const view = change === "close" ? split : { ...split, view_id: "replacement" };
    if (change === "close") {
      close();
      expect(second.isConnected).toBe(false);
    } else {
      act(() => publishSessionView({ session, attachment_id: "primary-owner", view }));
    }
    restore(resume(), view);
    await waitFor(() => expect(screen.getAllByRole("textbox", { name: "Terminal input" })).toHaveLength(2));
    const first = screen.getAllByRole("textbox", { name: "Terminal input" })[0];
    await waitFor(() => expect(document.activeElement).toBe(first));
    expect(first.closest(".view-pane")?.getAttribute("data-active")).toBe("true");
    expect(previous().enabled).toBe(false);
  });

  it("respects a shared zoom applied while the session was hidden", async () => {
    const { second, restore, previous } = await switchAway();
    const view = { ...split, revision: "2", zoomed_terminal_id: "a" };
    act(() => publishSessionView({ session, attachment_id: "primary-owner", view }));
    restore(resume(), view);
    await waitFor(() => expect(document.activeElement).toBe(screen.getAllByLabelText("Terminal input")[0]));
    expect(second.closest<HTMLElement>(".view-pane")?.style.visibility).toBe("hidden");
    expect(previous().enabled).toBe(false);
    expect(mocks.zoom).not.toHaveBeenCalled();
  });
});

describe("session compositor", () => {
  it("keeps layout refresh failures local and clears them after an explicit successful retry", async () => {
    mocks.request.mockRejectedValueOnce(new Error("Layout unavailable")).mockResolvedValue(initial);
    render(<SessionViewSurface {...props()} />);
    await waitFor(() => expect(screen.getByRole("alert").textContent).toContain("Layout unavailable"));
    expect(notifications.snapshot().entries).toEqual([]);
    fireEvent.click(screen.getByRole("button", { name: "Retry layout" }));
    await waitFor(() => expect(screen.queryByRole("alert")).toBeNull());
    expect(notifications.snapshot().entries).toEqual([]);
  });

  it("attributes a late pane-operation failure to its original session after switching tabs", async () => {
    let reject_split!: (error: Error) => void;
    const pending = new Promise<SessionView>((_resolve, reject) => { reject_split = reject; });
    mocks.request.mockImplementation((_target, action) => action.kind === "split" ? pending : Promise.resolve({ ...initial, session_id: action.session_id }));
    const actions = props();
    const mounted = render(<SessionViewSurface {...actions} />);
    await waitFor(() => expect(mocks.request).toHaveBeenCalled());
    fireEvent.click(paneAction("Split right"));
    mounted.rerender(<SessionViewSurface {...actions} session={{ ...session, session_id: "other", name: "Other" }} />);
    await act(async () => { reject_split(new Error("Could not spawn shell")); });
    expect(notifications.snapshot().entries).toMatchObject([{ title: { id: "pane.split_failed" }, source: "Root", message: "Could not spawn shell" }]);
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("reports confirmed layouts without counting retained ended panes", async () => {
    mocks.request.mockResolvedValue(split);
    const on_view = vi.fn();
    render(<SessionViewSurface {...props()} on_view={on_view} />);
    await waitFor(() => expect(on_view).toHaveBeenCalledWith(session, split));
    const surviving = { ...initial, revision: "2" };
    act(() => publishSessionView({ session, attachment_id: "primary-owner", view: surviving }));
    expect(on_view).toHaveBeenLastCalledWith(session, surviving);
    expect(screen.getAllByLabelText("Terminal input")).toHaveLength(2);
    expect(screen.getByRole("separator").getAttribute("aria-disabled")).toBe("true");
    act(() => publishSessionView({ session, attachment_id: "primary-owner", view: split }));
    expect(on_view).toHaveBeenCalledTimes(2);
  });

  it("puts focused-pane actions in the shared footer without remounting terminals", async () => {
    mocks.request.mockResolvedValue(split);
    const footer = document.createElement("footer");
    document.body.append(footer);
    const result = render(<SessionViewSurface {...props()} controls_container={footer} />);
    try {
      await waitFor(() => expect(screen.getAllByLabelText("Terminal input")).toHaveLength(2));
      expect(result.container.querySelector(".view-controls")).toBeNull();
      expect(footer.querySelector(".view-controls")).toBeTruthy();
      act(() => screen.getAllByLabelText("Terminal input")[1].focus());
      expect(screen.queryByRole("button", { name: "Split right" })).toBeNull();
      const split_button = paneAction("Split right");
      expect(footer.contains(split_button)).toBe(true);
      fireEvent.click(split_button);
      await waitFor(() => expect(mocks.request).toHaveBeenLastCalledWith(session.target,
        expect.objectContaining({ kind: "split", terminal_id: "b" })));
      expect(mocks.unmount).not.toHaveBeenCalled();
    } finally {
      result.unmount();
      footer.remove();
    }
  });

  it("focuses the visible terminal input when a cached tab's input precedes it", async () => {
    mocks.request.mockResolvedValue(initial);
    const actions = props();
    const mounted = render(<SessionViewSurface {...actions} />);
    const visible_input = screen.getByLabelText("Terminal input");
    const cached = document.createElement("div");
    cached.hidden = true;
    cached.append(document.createElement("textarea"));
    visible_input.before(cached);

    mounted.rerender(<SessionViewSurface {...actions} focus_request={{ session_key: sessionKey(session), terminal_id: null }} />);

    await waitFor(() => expect(document.activeElement).toBe(visible_input));
  });

  it("resumes the active split or its Find field after a workspace control takes focus", async () => {
    mocks.request.mockResolvedValue(split);
    const commands = vi.fn<(commands: AppCommand[]) => void>();
    const actions = { ...props(), on_pane_commands: commands };
    const mounted = render(<SessionViewSurface {...actions} />);
    const resume = () => mounted.rerender(<SessionViewSurface {...actions}
      focus_request={{ session_key: sessionKey(session), active_pane: true }} />);
    await waitFor(() => expect(screen.getAllByLabelText("Terminal input")).toHaveLength(2));
    const second = screen.getAllByLabelText("Terminal input")[1];
    act(() => { second.focus(); second.blur(); });
    resume();
    await waitFor(() => expect(document.activeElement).toBe(second));
    const find = commands.mock.lastCall?.[0].find((command) => command.id === COMMAND_IDS.findTerminal);
    act(() => { find?.run(); });
    const field = screen.getByRole<HTMLInputElement>("searchbox", { name: "Find in terminal" });
    fireEvent.change(field, { target: { value: "active" } });
    act(() => field.blur());
    resume();
    await waitFor(() => expect(document.activeElement).toBe(field));
    expect(field.value).toBe("active");
    expect(mocks.unmount).not.toHaveBeenCalled();
  });

  it("starts Find from the focused pane selection and keeps edits and case local until closed", async () => {
    mocks.request.mockResolvedValue(split);
    const renderer = {
      ...secondary_renderer,
      setViewport: vi.fn(),
      observeCellDimensions: () => () => {},
      getFindSelection: vi.fn(() => ""),
      find: vi.fn(),
      clearFind: vi.fn(),
      focus: vi.fn(),
    } as unknown as XtermRenderer;
    const commands = vi.fn<(commands: AppCommand[]) => void>();
    render(<SessionViewSurface {...props()} renderer={renderer} on_pane_commands={commands} />);
    await waitFor(() => expect(screen.getAllByLabelText("Terminal input")).toHaveLength(2));
    const [first, second] = screen.getAllByLabelText("Terminal input");
    function openFind() {
      const open = commands.mock.lastCall?.[0].find((command) => command.id === COMMAND_IDS.findTerminal);
      expect(open?.enabled).toBe(true);
      act(() => { open?.run(); });
      return screen.getByRole<HTMLInputElement>("searchbox", { name: "Find in terminal" });
    }
    act(() => second.focus());
    secondary_renderer.getFindSelection.mockReturnValueOnce("selected");
    const field = openFind();
    expect(second.closest(".view-pane")?.contains(field)).toBe(true);
    expect(field.value).toBe("selected");
    expect([field.selectionStart, field.selectionEnd]).toEqual([0, field.value.length]);
    expect(secondary_renderer.find).toHaveBeenCalledWith({ term: "selected", case_sensitive: false, whole_word: false });
    expect(renderer.getFindSelection).not.toHaveBeenCalled();
    fireEvent.change(field, { target: { value: "Match" } });
    expect(secondary_renderer.find).toHaveBeenLastCalledWith({ term: "Match", case_sensitive: false, whole_word: false });
    fireEvent.click(screen.getByRole("button", { name: "Match case", pressed: false }));
    expect(secondary_renderer.find).toHaveBeenLastCalledWith({ term: "Match", case_sensitive: true, whole_word: false });
    fireEvent.click(screen.getByRole("button", { name: "Match whole word", pressed: false }));
    expect(secondary_renderer.find).toHaveBeenLastCalledWith({ term: "Match", case_sensitive: true, whole_word: true });
    fireEvent.change(field, { target: { value: "MatchA" } });
    expect(secondary_renderer.find).toHaveBeenLastCalledWith({ term: "MatchA", case_sensitive: true, whole_word: true });
    expect(openFind().value).toBe("MatchA");
    expect(secondary_renderer.getFindSelection).toHaveBeenCalledOnce();
    expect(renderer.find).not.toHaveBeenCalled();

    act(() => first.focus());
    expect(screen.queryByRole("searchbox", { name: "Find in terminal" })).toBeNull();
    expect(secondary_renderer.clearFind).toHaveBeenCalledOnce();
    expect(secondary_renderer.focus).not.toHaveBeenCalled();

    const primary_field = openFind();
    expect(primary_field.value).toBe("");
    expect(screen.getByRole("button", { name: "Match whole word", pressed: false })).toBeTruthy();
    fireEvent.change(primary_field, { target: { value: "Root" } });
    expect(renderer.find).toHaveBeenLastCalledWith({ term: "Root", case_sensitive: false, whole_word: false });
    fireEvent.click(screen.getByRole("button", { name: "Match case", pressed: false }));
    expect(renderer.find).toHaveBeenLastCalledWith({ term: "Root", case_sensitive: true, whole_word: false });
    act(() => second.focus());
    expect(document.activeElement).toBe(second);
    expect(screen.getByRole<HTMLInputElement>("searchbox").value).toBe("MatchA");
    expect(secondary_renderer.find).toHaveBeenLastCalledWith({ term: "MatchA", case_sensitive: true, whole_word: true });
    expect(renderer.clearFind).toHaveBeenCalledOnce();
    act(() => first.focus());
    expect(document.activeElement).toBe(first);
    const restored = screen.getByRole<HTMLInputElement>("searchbox");
    expect(restored.value).toBe("Root");
    expect(renderer.find).toHaveBeenLastCalledWith({ term: "Root", case_sensitive: true, whole_word: false });
    expect(renderer.getFindSelection).toHaveBeenCalledOnce();
    fireEvent.keyDown(restored, { key: "Escape" });
    expect(renderer.clearFind).toHaveBeenCalledTimes(2);

    const reopened = openFind();
    expect(reopened.value).toBe("");
    fireEvent.change(reopened, { target: { value: "Root" } });
    expect(renderer.find).toHaveBeenLastCalledWith({ term: "Root", case_sensitive: false, whole_word: false });
    expect(secondary_renderer.find).toHaveBeenLastCalledWith({ term: "MatchA", case_sensitive: true, whole_word: true });
    expect(mocks.input).not.toHaveBeenCalled();
    expect(mocks.unmount).not.toHaveBeenCalled();
  });

  it("restores the selected match after another pane returns to latest output", async () => {
    mocks.request.mockResolvedValue(split);
    const range = { start: { x: 3, y: 6 }, end: { x: 8, y: 6 } };
    const latest = { above_latest: false, new_output: false };
    let status = { current: 0, total: 0, searching: false };
    let publish!: () => void;
    const renderer = {
      ...secondary_renderer, setViewport: vi.fn(), observeCellDimensions: () => () => {},
      getFindStatus: () => status, getFindRange: () => range, find: vi.fn(), clearFind: vi.fn(),
      subscribeFind: (listener: () => void) => { publish = listener; return () => {}; },
      getLatestOutputStatus: () => latest,
    } as unknown as XtermRenderer;
    Object.assign(secondary_renderer.latest, { above_latest: true });
    const commands = vi.fn<(commands: AppCommand[]) => void>();
    render(<SessionViewSurface {...props()} renderer={renderer} on_pane_commands={commands} />);
    await waitFor(() => expect(screen.getAllByLabelText("Terminal input")).toHaveLength(2));
    const [first, second] = screen.getAllByLabelText("Terminal input");
    function run(id: string) {
      const command = commands.mock.lastCall![0].find((item) => item.id === id)!;
      expect(command.enabled).toBe(true);
      act(() => { command.run(); });
    }
    run(COMMAND_IDS.findTerminal);
    fireEvent.change(screen.getByRole("searchbox"), { target: { value: "build" } });
    act(() => {
      status = { current: 2, total: 4, searching: false };
      publish();
    });
    act(() => second.focus());
    run(COMMAND_IDS.findTerminal);
    fireEvent.change(screen.getByRole("searchbox"), { target: { value: "log" } });
    run(COMMAND_IDS.latestOutput);
    expect(screen.queryByRole("searchbox")).toBeNull();
    act(() => first.focus());
    expect(renderer.find).toHaveBeenLastCalledWith({ term: "build", case_sensitive: false, whole_word: false }, range);
    expect(document.activeElement).toBe(first);
    act(() => second.focus());
    expect(screen.queryByRole("searchbox")).toBeNull();
  });

  it("suspends a hidden search and restores it without stealing focus from tab navigation", async () => {
    mocks.request.mockResolvedValue(split);
    const commands = vi.fn<(commands: AppCommand[]) => void>();
    const actions = { ...props(), on_pane_commands: commands };
    const tab = document.createElement("button");
    document.body.append(tab);
    const surface = (visible: boolean, focus_request?: PaneFocusRequest) =>
      <SessionViewSurface {...actions} pane_visible={visible} input_enabled={visible} focus_request={focus_request} />;
    const mounted = render(surface(true));
    try {
      await waitFor(() => expect(screen.getAllByLabelText("Terminal input")).toHaveLength(2));
      act(() => screen.getAllByLabelText("Terminal input")[1].focus());
      expect(screen.getAllByLabelText("Terminal input")[1].closest(".view-pane")?.getAttribute("data-active")).toBe("true");
      const open = commands.mock.lastCall?.[0].find((command) => command.id === COMMAND_IDS.findTerminal);
      expect(open?.enabled).toBe(true);
      act(() => { open?.run(); });
      fireEvent.change(screen.getByRole("searchbox"), { target: { value: "build" } });
      fireEvent.click(screen.getByRole("button", { name: "Match case" }));
      act(() => tab.focus());
      mounted.rerender(surface(false));
      expect(screen.queryByRole("searchbox")).toBeNull();
      expect(secondary_renderer.clearFind).toHaveBeenCalledOnce();
      secondary_renderer.find.mockClear();
      mounted.rerender(surface(true));
      const input = screen.getByRole<HTMLInputElement>("searchbox");
      expect(input.value).toBe("build");
      expect(document.activeElement).toBe(tab);
      expect(secondary_renderer.find).toHaveBeenCalledExactlyOnceWith({ term: "build", case_sensitive: true, whole_word: false });
      mounted.rerender(surface(true, { session_key: sessionKey(session), active_pane: true }));
      await waitFor(() => expect(document.activeElement).toBe(input));
      fireEvent.keyDown(input, { key: "Escape" });
      mounted.rerender(surface(false));
      mounted.rerender(surface(true));
      expect(screen.queryByRole("searchbox")).toBeNull();
    } finally {
      tab.remove();
    }
  });

  const gestures = ["single click", "typing", "refresh", "layout change", "double click", "drag", "manual pan", "lost focus", "modifier"] as const;
  it.each(gestures)("respects local panning when switching splits by %s", async (gesture) => {
    mocks.request.mockResolvedValue(split);
    const renderer = { ...secondary_renderer, setViewport: vi.fn(), observeCellDimensions: () => () => {} } as unknown as XtermRenderer;
    render(<SessionViewSurface {...props()} renderer={renderer} />);
    await waitFor(() => expect(screen.getAllByLabelText("Terminal input")).toHaveLength(2));
    const [first, second] = screen.getAllByLabelText("Terminal input");
    const viewport = first.closest<HTMLElement>(".view-viewport")!;
    Object.defineProperties(viewport, {
      clientWidth: { value: 500 }, clientHeight: { value: 400 },
      scrollWidth: { value: 640 }, scrollHeight: { value: 500 },
    });
    viewport.getBoundingClientRect = () => new DOMRect(80, 20, 500, 400);
    const pane = second.closest<HTMLElement>(".view-pane")!;
    pane.getBoundingClientRect = () => new DOMRect(408 - viewport.scrollLeft, 20 - viewport.scrollTop, 312, 500);
    const point = { button: 0, clientX: 450, clientY: 130, detail: 1 };
    const click = { ...point, ctrlKey: gesture === "modifier" };
    const press = (input: HTMLElement) => {
      fireEvent.mouseDown(input, click);
      act(() => input.focus());
    };
    const release = (input: HTMLElement) => {
      fireEvent.mouseUp(input, click);
      fireEvent.click(input, click);
    };
    vi.useFakeTimers();
    try {
      viewport.scrollTop = 50;
      press(second);
      expect(viewport.scrollLeft).toBe(0);
      if (gesture === "drag") fireEvent.mouseMove(second, { ...point, clientX: 480 });
      release(second);
      expect(viewport.scrollLeft).toBe(0);
      if (gesture === "double click") fireEvent.mouseDown(second, { ...point, detail: 2 });
      if (gesture === "refresh" || gesture === "layout change") {
        const revision = gesture === "refresh" ? split.revision : "2";
        act(() => publishSessionView({ session, attachment_id: "primary-owner", view: { ...split, revision } }));
      }
      if (gesture === "manual pan") {
        viewport.scrollLeft = 40;
        fireEvent.scroll(viewport);
      }
      if (gesture === "lost focus") act(() => first.focus());
      if (gesture === "typing") {
        fireEvent.keyDown(second, { key: "Shift", shiftKey: true });
        fireEvent.keyDown(second, { key: "A", shiftKey: true });
        expect(viewport.scrollLeft).toBe(140);
      }
      act(() => vi.advanceTimersByTime(600));
      const reveal = gesture === "single click" || gesture === "typing" || gesture === "refresh";
      expect(viewport.scrollLeft).toBe(reveal ? 140 : gesture === "manual pan" ? 40 : 0);
      expect(viewport.scrollTop).toBe(50);
      expect(document.activeElement).toBe(gesture === "lost focus" ? first : second);
      expect(secondary_renderer.jumpToLatestOutput).not.toHaveBeenCalled();
      expect(mocks.resize).not.toHaveBeenCalled();

      if (!reveal) return;
      viewport.scrollLeft = 0;
      press(second);
      release(second);
      act(() => vi.advanceTimersByTime(600));
      expect(viewport.scrollLeft).toBe(0);
    } finally {
      vi.useRealTimers();
    }
  });

  it.each(["menu", "command"])("reveals a clipped live split from the %s without resizing or leaving live output", async (source) => {
    const acquire = observeLayout();
    let visibility!: (ratio: number) => void;
    vi.stubGlobal("IntersectionObserver", class {
      target?: Element;
      constructor(callback: (entries: Partial<IntersectionObserverEntry>[]) => void, options: IntersectionObserverInit) {
        visibility = (ratio) => {
          expect(options.root).toBe(viewport);
          expect(this.target).toBe(pane);
          callback([{ target: pane, intersectionRatio: ratio, isIntersecting: true,
            boundingClientRect: pane.getBoundingClientRect(), rootBounds: frame }]);
        };
      }
      observe(target: Element) { this.target = target; }
      disconnect() {}
    });
    mocks.request.mockResolvedValue(split);
    const commands = vi.fn<(commands: AppCommand[]) => void>();
    const latest = () => commands.mock.lastCall![0].find((command) => command.id === COMMAND_IDS.latestOutput)!;
    render(<SessionViewSurface {...props()} on_pane_commands={commands} />);
    await waitFor(() => expect(screen.getAllByLabelText("Terminal input")).toHaveLength(2));
    const second = screen.getAllByLabelText("Terminal input")[1];
    const pane = second.closest<HTMLElement>(".view-pane")!;
    const viewport = second.closest<HTMLElement>(".view-viewport")!;
    const frame = new DOMRect(40, 20, 350, 220);
    Object.defineProperties(viewport, {
      clientWidth: { get: () => frame.width }, clientHeight: { get: () => frame.height },
      scrollWidth: { value: 640 }, scrollHeight: { value: 384 },
    });
    viewport.getBoundingClientRect = () => frame;
    pane.getBoundingClientRect = () => new DOMRect(368 - viewport.scrollLeft, 20 - viewport.scrollTop, 312, 384);
    // The cursor already fits horizontally. Reveal the full width and the live row near the bottom.
    const cursor = new DOMRect(376, 372, 8, 16);
    secondary_renderer.liveCursorRect.mockReturnValueOnce(cursor);
    act(() => second.focus());
    act(() => visibility(0.04));
    expect(latest().enabled).toBe(true);
    const action = "Return to latest output";
    expect(screen.queryByRole("button", { name: action })).toBeNull();
    if (source === "menu") fireEvent.click(paneAction(action));
    else act(() => { latest().run(); });
    await waitFor(() => expect(secondary_renderer.focus).toHaveBeenCalledOnce());
    expect(pane.getBoundingClientRect().left).toBeGreaterThanOrEqual(frame.left);
    expect(pane.getBoundingClientRect().right).toBeLessThanOrEqual(frame.right);
    expect(cursor.top - viewport.scrollTop).toBeGreaterThanOrEqual(frame.top);
    expect(cursor.bottom - viewport.scrollTop).toBeLessThanOrEqual(frame.bottom);
    expect(secondary_renderer.jumpToLatestOutput).not.toHaveBeenCalled();
    expect(acquire).not.toHaveBeenCalled();
    expect(mocks.zoom).not.toHaveBeenCalled();
    expect(mocks.resize).not.toHaveBeenCalled();
    expect(mocks.request).toHaveBeenCalledOnce();

    frame.height = 400;
    viewport.scrollTop = 0;
    // Fractional terminal cell widths can round down at the canvas edge.
    act(() => visibility(0.99998));
    expect(latest().enabled).toBe(false);
    fireEvent.click(screen.getByRole("button", { name: "Pane actions" }));
    const menu = within(screen.getByRole("group", { name: "Pane actions" }));
    expect(menu.queryByRole("button", { name: action })).toBeNull();
  });

  it("reveals the focused split's offscreen cursor and restores focus on return to latest output", async () => {
    Object.assign(secondary_renderer.latest, { above_latest: true, new_output: true });
    mocks.request.mockResolvedValue(split);
    const commands = vi.fn<(commands: AppCommand[]) => void>();
    render(<SessionViewSurface {...props()} on_pane_commands={commands} />);
    await waitFor(() => expect(screen.getAllByLabelText("Terminal input")).toHaveLength(2));
    const [first, second] = screen.getAllByLabelText("Terminal input");
    const viewport = second.closest<HTMLElement>(".view-viewport")!;
    const frame = new DOMRect(40, 20, 350, 220);
    Object.defineProperties(viewport, {
      clientWidth: { value: frame.width },
      clientHeight: { value: frame.height },
    });
    viewport.getBoundingClientRect = () => frame;
    const cursor = new DOMRect(650, 410, 8, 16);
    secondary_renderer.jumpToLatestOutput.mockReturnValueOnce(cursor);
    expect(screen.queryByRole("button", { name: /Return to latest output/ })).toBeNull();
    act(() => second.focus());
    const latest = await screen.findByRole("button", { name: /New output.*Return to latest output/ });
    expect(second.closest(".view-pane")?.contains(latest)).toBe(true);
    const jump = commands.mock.lastCall?.[0].find((command) => command.id === COMMAND_IDS.latestOutput);
    expect(jump?.enabled).toBe(true);
    fireEvent.click(latest);
    await waitFor(() => expect(secondary_renderer.focus).toHaveBeenCalledOnce());
    expect(secondary_renderer.jumpToLatestOutput).toHaveBeenCalledOnce();
    expect(cursor.left - viewport.scrollLeft).toBeGreaterThanOrEqual(frame.left);
    expect(cursor.right - viewport.scrollLeft).toBeLessThanOrEqual(frame.right);
    expect(cursor.top - viewport.scrollTop).toBeGreaterThanOrEqual(frame.top);
    expect(cursor.bottom - viewport.scrollTop).toBeLessThanOrEqual(frame.bottom);

    act(() => first.focus());
    expect(screen.queryByRole("button", { name: /Return to latest output/ })).toBeNull();
  });

  it("focuses the exact pane in a different host's existing view without changing shared zoom", async () => {
    const remote: SessionSummary = {
      ...session,
      target: { kind: "ssh", host_id: "sample-remote", destination: "sample.example" },
    };
    const local_key = sessionKey(session);
    const remote_key = sessionKey(remote);
    const focus_request = { session_key: remote_key, terminal_id: "b" };
    const actions = props();
    mocks.request.mockResolvedValue(split);
    const mounted = render(<SessionViewSurface {...actions} selected_session_key={local_key} />);
    const inputs = () => Array.from(mounted.container.querySelectorAll<HTMLTextAreaElement>(".view-pane:not([hidden]) textarea"));
    await waitFor(() => expect(inputs()).toHaveLength(2));
    const [local_primary, local_secondary] = inputs();
    mounted.rerender(<SessionViewSurface {...actions} session={remote} selected_session_key={remote_key} />);
    await waitFor(() => expect(inputs()).toHaveLength(2));
    const [remote_primary, remote_secondary] = inputs();
    expect(remote_secondary).not.toBe(local_secondary);

    mounted.rerender(<SessionViewSurface {...actions} selected_session_key={local_key} focus_request={focus_request} />);
    act(() => local_primary.focus());
    expect(document.activeElement).toBe(local_primary);
    const connects = mocks.connect.mock.calls.length;
    mounted.rerender(<SessionViewSurface {...actions} session={remote} selected_session_key={remote_key} focus_request={focus_request} />);
    await waitFor(() => expect(document.activeElement).toBe(remote_secondary));
    expect(remote_secondary.closest(".view-pane")?.getAttribute("data-active")).toBe("true");

    act(() => publishSessionView({ session: remote, attachment_id: "remote-owner", view: { ...split, revision: "2", zoomed_terminal_id: "a" } }));
    await waitFor(() => expect(document.activeElement).toBe(remote_primary));
    mounted.rerender(<SessionViewSurface {...actions} session={remote} selected_session_key={remote_key} focus_request={{ ...focus_request }} />);
    await waitFor(() => expect(document.activeElement).toBe(mounted.container.querySelector(".session-view")));
    expect(remote_primary.closest(".view-pane")?.getAttribute("data-active")).toBe("true");
    expect(remote_secondary.closest<HTMLElement>(".view-pane")?.style.visibility).toBe("hidden");
    expect(mocks.connect).toHaveBeenCalledTimes(connects);
    expect(mocks.reconnect).not.toHaveBeenCalled();
    expect(mocks.zoom).not.toHaveBeenCalled();
    expect(actions.on_select_terminal).not.toHaveBeenCalled();
  });

  it("waits for the requested host's view when selection changes before its pane mounts", async () => {
    const remote: SessionSummary = {
      ...session, target: { kind: "ssh", host_id: "sample-remote", destination: "sample.example" },
    };
    const remote_key = sessionKey(remote);
    const focus_request = { session_key: remote_key, terminal_id: "b" };
    const actions = props();
    mocks.request.mockResolvedValueOnce(split);
    const mounted = render(<SessionViewSurface {...actions} selected_session_key={sessionKey(session)} />);
    await waitFor(() => expect(screen.getAllByLabelText("Terminal input")).toHaveLength(2));
    const [local_primary, local_secondary] = screen.getAllByLabelText("Terminal input");
    act(() => local_primary.focus());

    mounted.rerender(<SessionViewSurface {...actions} selected_session_key={remote_key} focus_request={focus_request} />);
    await act(async () => new Promise<void>((resolve) => requestAnimationFrame(() => resolve())));
    expect(document.activeElement).toBe(local_primary);

    let publish!: (view: SessionView) => void;
    mocks.request.mockReturnValueOnce(new Promise<SessionView>((resolve) => { publish = resolve; }));
    mounted.rerender(<SessionViewSurface {...actions} session={remote} selected_session_key={remote_key} focus_request={focus_request} />);
    await act(async () => new Promise<void>((resolve) => requestAnimationFrame(() => resolve())));
    expect(document.activeElement).toBe(local_primary);

    await act(async () => publish(split));
    const remote_secondary = mounted.container.querySelectorAll<HTMLTextAreaElement>(".view-pane:not([hidden]) textarea")[1];
    expect(remote_secondary).toBeDefined();
    expect(remote_secondary).not.toBe(local_secondary);
    await waitFor(() => expect(document.activeElement).toBe(remote_secondary));
    expect(mocks.reconnect).not.toHaveBeenCalled();
    expect(mocks.zoom).not.toHaveBeenCalled();
  });

  it("focuses a root without waiting for its view and falls back when that view confirms no pane", async () => {
    let publish!: (value: SessionView | null) => void;
    mocks.request.mockReturnValueOnce(new Promise<SessionView | null>((resolve) => { publish = resolve; }));
    const actions = props();
    const root = { ...session, terminal_id: undefined };
    const session_key = sessionKey(root);
    const mounted = render(<SessionViewSurface {...actions} session={root} focus_request={{ session_key, terminal_id: null }} />);
    const root_input = await screen.findByLabelText("Terminal input");
    await waitFor(() => expect(document.activeElement).toBe(root_input));

    mounted.rerender(<SessionViewSurface {...actions} session={root} focus_request={{ session_key, terminal_id: "removed" }} />);
    await act(async () => new Promise<void>((resolve) => requestAnimationFrame(() => resolve())));
    expect(document.activeElement).toBe(root_input);
    await act(async () => publish(null));
    await waitFor(() => expect(document.activeElement).toBe(mounted.container.querySelector(".session-view")));
    expect(mocks.reconnect).not.toHaveBeenCalled();
  });

  it("can focus a pane's reconnect button without invoking it", async () => {
    mocks.request.mockResolvedValue(split);
    mocks.attachment_state = { ...initialAttachmentState(), phase: "disconnected", session: { ...session, terminal_id: "b" } };
    const actions = props();
    const mounted = render(<SessionViewSurface {...actions} />);
    const reconnect = await screen.findByRole("button", { name: "Reconnect terminal" });
    reconnect.closest(".view-pane")!.querySelector("textarea")!.disabled = true;
    mounted.rerender(<SessionViewSurface {...actions} focus_request={{ session_key: sessionKey(session), terminal_id: "b" }} />);
    await waitFor(() => expect(document.activeElement).toBe(reconnect));
    expect(mocks.reconnect).not.toHaveBeenCalled();
    expect(mocks.zoom).not.toHaveBeenCalled();
  });

  it("continues a held drag through confirmed views and renderer cell measurement refreshes", async () => {
    mocks.request.mockResolvedValue(split);
    const cell = { width: 313 / 40, height: 399 / 24 };
    let measure!: (next: typeof cell) => void;
    const renderer = {
      setViewport: vi.fn(),
      observeCellDimensions: (listener: typeof measure) => { measure = listener; listener(cell); return () => {}; },
    } as unknown as XtermRenderer;
    render(<SessionViewSurface {...props()} renderer={renderer} />);
    await waitFor(() => expect(screen.getAllByLabelText("Terminal input")).toHaveLength(2));
    const handle = screen.getByRole("separator");
    const inputs = screen.getAllByLabelText("Terminal input");
    const point = (position: number) => (position + 0.5) * cell.width;
    const nextView = (position: number, revision: string): SessionView => ({ ...split, revision,
      layout: { ...split.layout, ...{ weights: [position, 79 - position] } },
      panes: [{ ...split.panes[0], columns: position }, { ...split.panes[1], left: position + 1, columns: 79 - position }],
    });
    fireEvent.pointerDown(handle, { button: 0, clientX: point(40), clientY: 100 });
    fireEvent.pointerMove(handle, { clientX: point(41), clientY: 100 });
    await waitFor(() => expect(mocks.divider).toHaveBeenCalledTimes(1));
    await act(async () => {
      publishPaneResizeResult({ session, attachment_id: "primary-owner", request_id: mocks.divider.mock.lastCall![1], view: nextView(41, "2"), error: null });
      measure({ width: 321 / 41, height: 399 / 24 });
    });
    expect(screen.getByRole("separator")).toBe(handle);
    expect(captured.get(handle)).toBe(1);
    fireEvent.pointerMove(handle, { clientX: point(43), clientY: 100 });
    await waitFor(() => expect(mocks.divider).toHaveBeenCalledTimes(2));
    expect(mocks.divider.mock.lastCall![0]).toMatchObject({ expected_revision: "2", position: 43 });
    await act(async () => {
      publishPaneResizeResult({ session, attachment_id: "primary-owner", request_id: mocks.divider.mock.lastCall![1], view: nextView(43, "3"), error: null });
      measure({ width: 336 / 43, height: 399 / 24 });
      publishSessionView({ session, attachment_id: "observer", view: nextView(43, "3") });
    });
    expect(captured.get(handle)).toBe(1);
    expect(screen.getAllByLabelText("Terminal input")).toEqual(inputs);
    expect(mocks.unmount).not.toHaveBeenCalled();
    fireEvent.pointerUp(handle, { clientX: point(43), clientY: 100 });
    expect(captured.has(handle)).toBe(false);
    expect(paneAction("Split right").hasAttribute("disabled")).toBe(false);
    expect(mocks.divider).toHaveBeenCalledTimes(2);
  });

  it("drags the server divider without remounting panes or blocking terminal input, and keeps keyboard resize serialized after Escape", async () => {
    mocks.request.mockResolvedValue(split);
    const actions = props();
    const prefix_settings = { document: { schema_version: 1 as const, overrides: [] }, bindings: new Map(), platform: "other" as const };
    render(<SessionViewSurface {...actions} prefix_settings={prefix_settings} />);
    await waitFor(() => expect(screen.getAllByLabelText("Terminal input")).toHaveLength(2));
    const inputs = screen.getAllByLabelText("Terminal input");
    act(() => inputs[1].focus());
    const handle = screen.getByRole("separator");
    fireEvent.pointerDown(handle, { button: 0, clientX: 324, clientY: 100 });
    fireEvent.pointerMove(handle, { clientX: 364, clientY: 100 });
    await waitFor(() => expect(mocks.divider).toHaveBeenCalledTimes(1));
    expect(mocks.divider).toHaveBeenCalledExactlyOnceWith({ view_id: "view", expected_revision: "1", split_path: [], boundary: 0, position: 45 }, expect.any(String));
    expect(inputs[1].closest<HTMLElement>(".view-pane")?.style.left).toBe("328px");
    expect(document.activeElement).toBe(inputs[1]);
    fireEvent.keyDown(window, { key: "Escape" });
    fireEvent.keyDown(inputs[1], { key: "b", code: "KeyB", ctrlKey: true });
    fireEvent.keyDown(inputs[1], { key: "ArrowRight", ctrlKey: true });
    expect(mocks.resize).not.toHaveBeenCalled();
    const input = new Uint8Array([120]);
    act(() => mocks.mounted_inputs[0](input));
    expect(actions.onInput).toHaveBeenCalledExactlyOnceWith(input);
    const request_id = mocks.divider.mock.lastCall![1];
    const next: SessionView = { ...split, revision: "2", layout: { kind: "split", axis: "horizontal", weights: [45, 34], children: [{ kind: "terminal", terminal_id: "a" }, { kind: "terminal", terminal_id: "b" }] },
      panes: [{ ...split.panes[0], columns: 45 }, { ...split.panes[1], left: 46, columns: 34 }] };
    await act(async () => publishPaneResizeResult({ session, attachment_id: "primary-owner", request_id, view: next, error: null }));
    expect(inputs[1].closest<HTMLElement>(".view-pane")?.style.left).toBe("368px");
    expect(screen.getAllByLabelText("Terminal input")).toEqual(inputs);
    expect(document.activeElement).toBe(inputs[1]);
    expect(mocks.mount).toHaveBeenCalledTimes(2);
    expect(mocks.unmount).not.toHaveBeenCalled();
    expect(paneAction("Split right").hasAttribute("disabled")).toBe(false);
  });

  it("reads a synchronous newer view before React renders a batched observer update and divider ACK", async () => {
    mocks.request.mockResolvedValue(split);
    render(<SessionViewSurface {...props()} />);
    await waitFor(() => expect(screen.getAllByLabelText("Terminal input")).toHaveLength(2));
    const handle = screen.getByRole("separator");
    fireEvent.pointerDown(handle, { button: 0, clientX: 324 });
    fireEvent.pointerMove(handle, { clientX: 332 });
    await waitFor(() => expect(mocks.divider).toHaveBeenCalledTimes(1));
    fireEvent.pointerMove(handle, { clientX: 340 });
    const request_id = mocks.divider.mock.lastCall![1];
    await act(async () => {
      publishSessionView({ session, attachment_id: "observer", view: { ...split, revision: "9" } });
      publishPaneResizeResult({ session, attachment_id: "primary-owner", request_id, view: { ...split, revision: "2" }, error: null });
    });
    expect(mocks.divider).toHaveBeenCalledTimes(1);
    expect(paneAction("Split right").hasAttribute("disabled")).toBe(false);
  });

  it("rejects a drag on an old rendered handle when topology changes in the same batch", async () => {
    mocks.request.mockResolvedValue(split);
    render(<SessionViewSurface {...props()} />);
    await waitFor(() => expect(screen.getAllByLabelText("Terminal input")).toHaveLength(2));
    const old_handle = screen.getByRole("separator");
    const vertical: SessionView = { ...split, revision: "2", layout: { kind: "split", axis: "vertical", children: [{ kind: "terminal", terminal_id: "a" }, { kind: "terminal", terminal_id: "b" }] },
      panes: [{ ...split.panes[0], columns: 80, rows: 12 }, { ...split.panes[1], left: 0, top: 13, columns: 80, rows: 11 }] };
    await act(async () => {
      publishSessionView({ session, attachment_id: "observer", view: vertical });
      fireEvent.pointerDown(old_handle, { button: 0, clientX: 324, clientY: 100 });
      fireEvent.pointerMove(old_handle, { clientX: 332, clientY: 100 });
    });
    expect(mocks.divider).not.toHaveBeenCalled();
    const new_handle = screen.getByRole("separator");
    expect(new_handle.getAttribute("aria-orientation")).toBe("horizontal");
    fireEvent.pointerDown(new_handle, { button: 0, clientX: 100, clientY: 200 });
    fireEvent.pointerMove(new_handle, { clientX: 100, clientY: 216 });
    await waitFor(() => expect(mocks.divider).toHaveBeenCalledTimes(1));
    expect(mocks.divider).toHaveBeenCalledExactlyOnceWith({ view_id: "view", expected_revision: "2", split_path: [], boundary: 0, position: 13 }, expect.any(String));
    await act(async () => publishPaneResizeResult({ session, attachment_id: "primary-owner", request_id: mocks.divider.mock.lastCall![1], view: { ...vertical, revision: "3" }, error: null }));
  });

  it.each(["primary", "secondary", "disconnect"])("cancels pointer work on %s ending or interruption and drops its pending target", async (ending) => {
    mocks.request.mockResolvedValue(split);
    const actions = props();
    const mounted = render(<SessionViewSurface {...actions} />);
    await waitFor(() => expect(screen.getAllByLabelText("Terminal input")).toHaveLength(2));
    const handle = screen.getByRole("separator");
    fireEvent.pointerDown(handle, { button: 0, clientX: 324 });
    fireEvent.pointerMove(handle, { clientX: 332 });
    await waitFor(() => expect(mocks.divider).toHaveBeenCalledTimes(1));
    fireEvent.pointerMove(handle, { clientX: 340 });
    if (ending === "secondary") mocks.attachment_state = { ...initialAttachmentState(), session: { ...session, terminal_id: "b" }, phase: "ended" };
    mounted.rerender(<SessionViewSurface {...actions} phase={ending === "primary" ? "ended" : ending === "disconnect" ? "reconnecting" : "attached"} />);
    const request_id = mocks.divider.mock.lastCall![1];
    await act(async () => publishPaneResizeResult({ session, attachment_id: "primary-owner", request_id, view: null,
      error: { code: "session_not_found", message: "The terminal ended during resize." } }));
    expect(mocks.divider).toHaveBeenCalledTimes(1);
    expect(screen.queryByRole("alert")).toBeNull();
    expect(mocks.unmount).not.toHaveBeenCalled();
  });
  it("resizes focused secondary panes through ownership and renders weighted server geometry without remounting", async () => {
    mocks.request.mockResolvedValue(split);
    const commands = vi.fn();
    const prefix_settings = { document: { schema_version: 1 as const, overrides: [] }, bindings: new Map(), platform: "other" as const };
    render(<SessionViewSurface {...props()} prefix_settings={prefix_settings} on_pane_commands={commands} />);
    await waitFor(() => expect(screen.getAllByLabelText("Terminal input")).toHaveLength(2));
    const second = screen.getAllByLabelText("Terminal input")[1];
    act(() => second.focus());
    fireEvent.keyDown(second, { key: "b", code: "KeyB", ctrlKey: true });
    fireEvent.keyDown(second, { key: "ArrowLeft", ctrlKey: true });
    await waitFor(() => expect(mocks.resize).toHaveBeenCalledWith("b", "left", 1, expect.any(String)));
    await waitFor(() => expect(second.closest<HTMLElement>(".view-pane")?.style.width).toBe("208px"));
    expect(second.closest<HTMLElement>(".view-pane")?.style.left).toBe("432px");
    expect(mocks.mount).toHaveBeenCalledTimes(2);
    expect(mocks.unmount).not.toHaveBeenCalled();
    const pane_commands = commands.mock.lastCall![0] as AppCommand[];
    expect(pane_commands.filter((command) => command.id.startsWith("pane.resize_"))).toHaveLength(4);
    await act(async () => pane_commands.find((command) => command.id === "pane.resize_down")!.run());
    expect(mocks.resize).toHaveBeenLastCalledWith("b", "down", 1, expect.any(String));
  });

  it("queues repeated resize deltas while awaiting an exact acknowledgement and keeps zoom on rejection", async () => {
    vi.useFakeTimers({ toFake: ["Date"] });
    mocks.request.mockResolvedValue({ ...split, zoomed_terminal_id: "b" });
    mocks.resize.mockImplementation(async () => {});
    const prefix_settings = { document: { schema_version: 1 as const, overrides: [] }, bindings: new Map(), platform: "other" as const };
    render(<SessionViewSurface {...props()} prefix_settings={prefix_settings} />);
    await waitFor(() => expect(screen.getAllByLabelText("Terminal input")).toHaveLength(2));
    const second = screen.getAllByLabelText("Terminal input")[1];
    await waitFor(() => expect(document.activeElement).toBe(second));
    fireEvent.keyDown(second, { key: "b", code: "KeyB", ctrlKey: true });
    fireEvent.keyDown(second, { key: "ArrowRight", altKey: true });
    fireEvent.keyDown(second, { key: "ArrowRight", altKey: true, repeat: true });
    fireEvent.keyDown(second, { key: "ArrowRight", altKey: true, repeat: true });
    expect(mocks.resize).toHaveBeenCalledTimes(1);
    const first_request = mocks.resize.mock.lastCall![3];
    await act(async () => publishPaneResizeResult({ session, attachment_id: "primary-owner", request_id: first_request, view: { ...split, revision: "2" }, error: null }));
    await waitFor(() => expect(mocks.resize).toHaveBeenCalledTimes(2));
    expect(mocks.resize).toHaveBeenLastCalledWith("b", "right", 10, expect.any(String));
    const second_request = mocks.resize.mock.lastCall![3];
    await act(async () => {
      publishSessionView({ session, attachment_id: "primary-owner", view: { ...split, revision: "3", zoomed_terminal_id: "b" } });
      publishPaneResizeResult({ session, attachment_id: "primary-owner", request_id: second_request, view: null, error: { code: "layout_lease_required", message: "Take resize control." } });
    });
    expect(notifications.snapshot().entries).toMatchObject([{ title: { id: "pane.resize_failed" }, message: "Take resize control." }]);
    expect(screen.queryByRole("alert")).toBeNull();
    expect(second.closest<HTMLElement>(".view-pane")?.style.width).toBe("640px");
    expect(mocks.unmount).not.toHaveBeenCalled();
  });
  it.each(["primary", "secondary"])("cancels queued resize work when the %s pane ends and retains its final screen", async (ended) => {
    mocks.request.mockResolvedValue(split);
    mocks.resize.mockImplementation(async () => {});
    const prefix_settings = { document: { schema_version: 1 as const, overrides: [] }, bindings: new Map(), platform: "other" as const };
    const actions = props();
    const mounted = render(<SessionViewSurface {...actions} prefix_settings={prefix_settings} />);
    await waitFor(() => expect(screen.getAllByLabelText("Terminal input")).toHaveLength(2));
    await waitFor(() => expect(paneAction("Split right").hasAttribute("disabled")).toBe(false));
    const input = screen.getAllByLabelText("Terminal input")[0];
    fireEvent.keyDown(input, { key: "b", code: "KeyB", ctrlKey: true });
    fireEvent.keyDown(input, { key: "ArrowRight", ctrlKey: true });
    fireEvent.keyDown(input, { key: "ArrowRight", ctrlKey: true, repeat: true });
    expect(mocks.resize).toHaveBeenCalledTimes(1);
    const request_id = mocks.resize.mock.lastCall![3];
    if (ended === "secondary") mocks.attachment_state = { ...initialAttachmentState(), session: { ...session, terminal_id: "b" }, phase: "ended" };
    mounted.rerender(<SessionViewSurface {...actions} phase={ended === "primary" ? "ended" : "attached"} prefix_settings={prefix_settings} />);
    await waitFor(() => expect(paneAction("Split right").hasAttribute("disabled")).toBe(true));
    await act(async () => publishPaneResizeResult({ session, attachment_id: "primary-owner", request_id, view: null, error: { code: "session_not_found", message: "The terminal ended during resize." } }));
    expect(screen.queryByRole("alert")).toBeNull();
    expect(screen.getAllByLabelText("Terminal input")[0]).toBe(input);
    expect(mocks.resize).toHaveBeenCalledTimes(1);
    expect(mocks.unmount).not.toHaveBeenCalled();
  });

  it.each([false, true])("isolates resize workers across session changes and stale results (rejected=%s)", async (rejected) => {
    const other_session = { ...session, session_id: "other", view_id: "other-view" };
    const other_view = { ...split, session_id: "other", view_id: "other-view" };
    mocks.request.mockImplementation((_target, action) => Promise.resolve(action.session_id === "other" ? other_view : split));
    mocks.resize.mockImplementation(async () => {});
    const resize_other = vi.fn(async () => {});
    const stop_other = registerAttachmentControl({ attachmentId: () => "other-owner", session: () => other_session, connection: () => ({ phase: "attached", error_code: null }),
      layoutLease: () => ({ held: true, owned_by_client: true }), requestResizeControl: async () => {},
      resizeWithWindow: () => false, toggleResizeWithWindow: async () => {}, enqueueViewportResize: () => {}, proposeViewportSize: () => null,
      layoutOwned: () => true, setViewZoom: async () => {}, resizePane: resize_other, resizeDivider: vi.fn(async () => {}), reconnect: async () => null, reset: () => {} });
    try {
      const prefix_settings = { document: { schema_version: 1 as const, overrides: [] }, bindings: new Map(), platform: "other" as const };
      const actions = props();
      const mounted = render(<SessionViewSurface {...actions} prefix_settings={prefix_settings} />);
      await waitFor(() => expect(screen.getAllByLabelText("Terminal input")).toHaveLength(2));
      let input = screen.getAllByLabelText("Terminal input")[0];
      // Settle the initial view and prefix effects before sending the binding.
      await act(async () => { input.focus(); });
      fireEvent.keyDown(input, { key: "b", code: "KeyB", ctrlKey: true });
      fireEvent.keyDown(input, { key: "ArrowRight", ctrlKey: true });
      await waitFor(() => expect(mocks.resize).toHaveBeenCalledTimes(1));
      const stale_id = mocks.resize.mock.lastCall![3];
      mounted.rerender(<SessionViewSurface {...actions} session={other_session} prefix_settings={prefix_settings} />);
      await waitFor(() => expect(mocks.request).toHaveBeenLastCalledWith(other_session.target, { kind: "get", session_id: "other" }));
      input = screen.getAllByLabelText("Terminal input")[0];
      await waitFor(() => expect(input.closest<HTMLElement>(".view-pane")?.style.width).toBe("320px"));
      fireEvent.keyDown(input, { key: "b", code: "KeyB", ctrlKey: true });
      fireEvent.keyDown(input, { key: "ArrowLeft", altKey: true });
      await waitFor(() => expect(resize_other).toHaveBeenCalledTimes(1));
      const fresh_id = (resize_other.mock.lastCall as unknown as [string, string, number, string])[3];
      await act(async () => publishPaneResizeResult(rejected
        ? { session, attachment_id: "primary-owner", request_id: stale_id, view: null, error: { code: "invalid_request", message: "Stale resize failed." } }
        : { session, attachment_id: "primary-owner", request_id: stale_id, view: { ...split, revision: "99" }, error: null }));
      expect(screen.queryByText("Stale resize failed.")).toBeNull();
      fireEvent.keyDown(input, { key: "ArrowLeft", altKey: true, repeat: true });
      await act(async () => publishPaneResizeResult({ session: other_session, attachment_id: "other-owner", request_id: fresh_id, view: { ...other_view, revision: "2" }, error: null }));
      await waitFor(() => expect(resize_other).toHaveBeenCalledTimes(2));
      const next_id = (resize_other.mock.lastCall as unknown as [string, string, number, string])[3];
      await act(async () => publishPaneResizeResult({ session: other_session, attachment_id: "other-owner", request_id: next_id, view: { ...other_view, revision: "3" }, error: null }));
      expect(screen.queryByRole("alert")).toBeNull();
    } finally { stop_other(); }
  });

  it("reports hidden split-pane failures with a targeted retry and keeps them in history after close", async () => {
    const store = new NotificationStore();
    let registry!: AttachmentNotifications;
    function Registry() { registry = useNotificationEnvironment()!.attachments; return null; }
    const other = { ...session, session_id: "other", terminal_id: "other-a", view_id: "other-view" };
    const other_view = { ...initial, session_id: "other", view_id: "other-view", panes: [{ ...initial.panes[0], terminal_id: "other-a" }], terminals: [terminal("other-a")] };
    mocks.request.mockImplementation((_target, action) => Promise.resolve(action.session_id === "other" ? other_view : split));
    const open_keys = new Set([sessionKey(session), sessionKey(other)]);
    const actions = props();
    const view = (active: SessionSummary, keys = open_keys) => <NotificationProvider store={store}>
      <Registry /><SessionViewSurface {...actions} session={active} open_session_keys={keys} />
    </NotificationProvider>;
    const mounted = render(view(session));
    await waitFor(() => expect(mocks.connect).toHaveBeenCalledOnce());
    const secondary = screen.getAllByLabelText("Terminal input")[1];
    mounted.rerender(view(other));
    await waitFor(() => expect(secondary.closest<HTMLElement>(".view-pane")?.hidden).toBe(true));
    mocks.attachment_state = { ...initialAttachmentState(), session: { ...session, terminal_id: "b" }, phase: "error", error_code: "ssh_authentication_required", message: "Secondary authentication failed" };
    mounted.rerender(view(other));
    await waitFor(() => expect(store.snapshot().entries).toHaveLength(1));
    expect(screen.queryByText("Secondary authentication failed")).toBeNull();
    expect(store.snapshot().entries[0]).toMatchObject({ title: { id: "attachment.connection_failed" }, source: { id: "attachment.local_source", values: { name: "Root" } } });
    const owner = store.snapshot().entries[0].actions![0].args!.value;
    await act(async () => registry.reconnect(owner));
    expect(mocks.reconnect).toHaveBeenCalledOnce();
    expect(actions.on_select_terminal).not.toHaveBeenCalled();
    mounted.rerender(view(other, new Set([sessionKey(other)])));
    await waitFor(() => expect(registry.canReconnect(owner)).toBe(false));
    expect(store.snapshot().entries).toHaveLength(1);
    expect(store.snapshot().entries[0].actions).toEqual([]);
  });

  it("blocks all pane input and prefix actions while disabled, then resumes without reconnecting", async () => {
    mocks.request.mockResolvedValue(split);
    const actions = props();
    const prefix_settings = { document: { schema_version: 1 as const, overrides: [] }, bindings: new Map(), platform: "other" as const };
    const mounted = render(<SessionViewSurface {...actions} prefix_settings={prefix_settings} />);
    await waitFor(() => expect(mocks.connect).toHaveBeenCalledOnce());
    const [primary_input, secondary_input] = mocks.mounted_inputs;
    const bytes = new Uint8Array([97]);
    primary_input(bytes);
    secondary_input(bytes);
    expect(actions.onInput).toHaveBeenCalledExactlyOnceWith(bytes);
    expect(mocks.input).toHaveBeenCalledExactlyOnceWith(bytes);
    actions.onInput.mockClear();
    mocks.input.mockClear();

    const [first, second] = screen.getAllByLabelText("Terminal input");
    act(() => second.focus());
    fireEvent.keyDown(second, { key: "b", code: "KeyB", ctrlKey: true });
    expect(screen.getByText("Ctrl+B", { selector: "strong" })).toBeTruthy();
    mounted.rerender(<SessionViewSurface {...actions} prefix_settings={prefix_settings} input_enabled={false} />);
    primary_input(bytes);
    secondary_input(bytes);
    const requests = mocks.request.mock.calls.length;
    for (const input of [first, second]) {
      fireEvent.keyDown(input, { key: "b", code: "KeyB", ctrlKey: true });
      fireEvent.keyDown(input, { key: "b", code: "KeyB", ctrlKey: true });
      fireEvent.keyDown(input, { key: "v", code: "KeyV" });
    }
    expect(screen.queryByText("Ctrl+B", { selector: "strong" })).toBeNull();
    expect(actions.onInput).not.toHaveBeenCalled();
    expect(mocks.input).not.toHaveBeenCalled();
    expect(mocks.request).toHaveBeenCalledTimes(requests);

    mounted.rerender(<SessionViewSurface {...actions} prefix_settings={prefix_settings} />);
    primary_input(bytes);
    secondary_input(bytes);
    fireEvent.keyDown(second, { key: "b", code: "KeyB", ctrlKey: true });
    fireEvent.keyDown(second, { key: "b", code: "KeyB", ctrlKey: true });
    expect(actions.onInput).toHaveBeenCalledExactlyOnceWith(bytes);
    expect(mocks.input).toHaveBeenNthCalledWith(1, bytes);
    expect(mocks.input).toHaveBeenNthCalledWith(2, new Uint8Array([2]));
    expect(mocks.mount).toHaveBeenCalledTimes(2);
    expect(mocks.unmount).not.toHaveBeenCalled();
    expect(mocks.connect).toHaveBeenCalledOnce();
    expect(mocks.detach).not.toHaveBeenCalled();
  });

  it("blocks renderer-held input and prefix events from cached secondary panes while hidden", async () => {
    const other = { ...session, session_id: "other", terminal_id: "other-a", view_id: "other-view" };
    const other_view = { ...initial, session_id: "other", view_id: "other-view", panes: [{ ...initial.panes[0], terminal_id: "other-a" }], terminals: [terminal("other-a")] };
    mocks.request.mockImplementation((_target, action) => Promise.resolve(action.session_id === "other" ? other_view : split));
    const open_session_keys = new Set([sessionKey(session), sessionKey(other)]);
    const prefix_settings = { document: { schema_version: 1 as const, overrides: [] }, bindings: new Map(), platform: "other" as const };
    const actions = props();
    const mounted = render(<SessionViewSurface {...actions} open_session_keys={open_session_keys} prefix_settings={prefix_settings} />);
    await waitFor(() => expect(mocks.connect).toHaveBeenCalledOnce());
    const secondary_input = mocks.mounted_inputs[1];
    const secondary = screen.getAllByLabelText("Terminal input")[1];
    mounted.rerender(<SessionViewSurface {...actions} session={other} open_session_keys={open_session_keys} prefix_settings={prefix_settings} />);
    await waitFor(() => expect(secondary.closest<HTMLElement>(".view-pane")?.hidden).toBe(true));
    secondary_input(new Uint8Array([97]));
    fireEvent.keyDown(secondary, { key: "b", code: "KeyB", ctrlKey: true });
    fireEvent.keyDown(secondary, { key: "b", code: "KeyB", ctrlKey: true });
    expect(mocks.input).not.toHaveBeenCalled();
    expect(actions.onInput).not.toHaveBeenCalled();
    expect(screen.queryByText("Ctrl+B", { selector: "strong" })).toBeNull();
    mounted.rerender(<SessionViewSurface {...actions} open_session_keys={open_session_keys} prefix_settings={prefix_settings} />);
    await waitFor(() => expect(secondary.closest<HTMLElement>(".view-pane")?.hidden).toBe(false));
    secondary_input(new Uint8Array([98]));
    expect(mocks.input).toHaveBeenCalledExactlyOnceWith(new Uint8Array([98]));
    expect(mocks.connect).toHaveBeenCalledOnce();
    expect(mocks.unmount).not.toHaveBeenCalled();
    expect(mocks.detach).not.toHaveBeenCalled();
  });

  it("updates a single pane's active outline when rendered cell dimensions change", async () => {
    mocks.request.mockResolvedValue(initial);
    let measure!: (cell: { width: number; height: number }) => void;
    const stop = vi.fn();
    const renderer = {
      setViewport: vi.fn(),
      observeCellDimensions: vi.fn((callback) => { measure = callback; return stop; }),
    } as unknown as XtermRenderer;
    const mounted = render(<SessionViewSurface {...props()} renderer={renderer} />);
    await waitFor(() => expect(screen.getByLabelText("Terminal input").closest<HTMLElement>(".view-pane")?.style.width).toBe("640px"));
    act(() => measure({ width: 10, height: 20 }));
    const pane = screen.getByLabelText("Terminal input").closest<HTMLElement>(".view-pane")!;
    expect(pane.dataset.active).toBe("true");
    expect(pane.style.width).toBe("800px");
    expect(pane.style.height).toBe("480px");
    act(() => measure({ width: 7, height: 15 }));
    expect(pane.style.width).toBe("560px");
    expect(pane.style.height).toBe("360px");
    mounted.unmount();
    expect(stop).toHaveBeenCalled();
  });

  it("keeps split pane channels mounted and reports their output to the owning tab after switching", async () => {
    const other = { ...session, session_id: "other", terminal_id: "other-a", view_id: "other-view" };
    const other_view = { ...initial, session_id: "other", view_id: "other-view", panes: [{ ...initial.panes[0], terminal_id: "other-a" }], terminals: [terminal("other-a")] };
    mocks.request.mockImplementation((_target, action) => Promise.resolve(action.session_id === "other" ? other_view : split));
    const open_session_keys = new Set([sessionKey(session), sessionKey(other)]);
    const on_live_output = vi.fn();
    const actions = { ...props(), on_live_output };
    const mounted = render(<SessionViewSurface {...actions} open_session_keys={open_session_keys} />);
    await waitFor(() => expect(mocks.connect).toHaveBeenCalledTimes(1));
    mounted.rerender(<SessionViewSurface {...actions} session={other} open_session_keys={open_session_keys} />);
    await waitFor(() => expect(mocks.request).toHaveBeenCalledWith(other.target, { kind: "get", session_id: "other" }));
    expect(mocks.detach).not.toHaveBeenCalled();
    const update = { pane: Symbol(), unread: true };
    mocks.observe_output.mock.lastCall![0]!(update);
    expect(on_live_output).toHaveBeenCalledExactlyOnceWith(sessionKey(session), update);
    mounted.rerender(<SessionViewSurface {...actions} open_session_keys={open_session_keys} />);
    await waitFor(() => expect(screen.getAllByLabelText("Terminal input")).toHaveLength(2));
    expect(mocks.connect).toHaveBeenCalledTimes(1);
    expect(mocks.detach).not.toHaveBeenCalled();
    mounted.rerender(<SessionViewSurface {...actions} session={other} open_session_keys={new Set([sessionKey(other)])} />);
    await waitFor(() => expect(mocks.detach).toHaveBeenCalled());
  });

  it("keeps the cached layout and border dimensions while disconnected", async () => {
    mocks.request.mockResolvedValue(split);
    const actions = props();
    const mounted = render(<SessionViewSurface {...actions} />);
    await waitFor(() => expect(screen.getAllByLabelText("Terminal input")).toHaveLength(2));
    mounted.rerender(<SessionViewSurface {...actions} phase="disconnected" />);
    const panes = screen.getAllByLabelText("Terminal input").map((input) => input.closest<HTMLElement>(".view-pane")!);
    expect(panes.map((pane) => pane.style.width)).toEqual(["320px", "312px"]);
    expect(panes.map((pane) => pane.style.height)).toEqual(["384px", "384px"]);
  });

  it("keeps local pane navigation and controls while disconnected without changing the server layout", async () => {
    mocks.request.mockResolvedValue(split);
    const actions = { ...props(), on_command: vi.fn() };
    const prefix_settings = { document: { schema_version: 1 as const, overrides: [] }, bindings: new Map(), platform: "other" as const };
    const mounted = render(<SessionViewSurface {...actions} prefix_settings={prefix_settings} />);
    await waitFor(() => expect(screen.getAllByLabelText("Terminal input")).toHaveLength(2));
    mounted.rerender(<SessionViewSurface {...actions} phase="disconnected" prefix_settings={prefix_settings} />);
    const [first, second] = screen.getAllByLabelText("Terminal input");
    act(() => first.focus());
    expect(paneAction("Split right").disabled).toBe(true);
    mocks.request.mockClear();
    fireEvent.keyDown(first, { key: "b", code: "KeyB", ctrlKey: true });
    fireEvent.keyDown(first, { key: "ArrowRight", code: "ArrowRight" });
    await waitFor(() => expect(document.activeElement).toBe(second));
    fireEvent.keyDown(second, { key: "b", code: "KeyB", ctrlKey: true });
    fireEvent.keyDown(second, { key: "v", code: "KeyV" });
    for (const key of ["n", "p", "b", ":"]) {
      fireEvent.keyDown(second, { key: "b", code: "KeyB", ctrlKey: true });
      fireEvent.keyDown(second, { key });
    }
    expect(actions.on_command.mock.calls).toEqual([
      ["tab.next"], ["tab.previous"], ["tab.last_used"], ["view.show_command_palette"],
    ]);
    expect(mocks.request).not.toHaveBeenCalled();
    expect(mocks.unmount).not.toHaveBeenCalled();
    expect(screen.getAllByLabelText("Terminal input")).toEqual([first, second]);
  });

  it("reconnects the selected pane without reconnecting its sibling", async () => {
    mocks.request.mockResolvedValue(split);
    const actions = { ...props(), on_reconnect: vi.fn() };
    const mounted = render(<SessionViewSurface {...actions} />);
    await waitFor(() => expect(screen.getAllByLabelText("Terminal input")).toHaveLength(2));
    mocks.attachment_state = { ...initialAttachmentState(), phase: "disconnected", session: { ...session, terminal_id: "b" } };
    mounted.rerender(<SessionViewSurface {...actions} phase="disconnected" />);
    const [primary, secondary] = screen.getAllByRole("button", { name: "Reconnect terminal" });
    fireEvent.click(secondary);
    expect(mocks.reconnect).toHaveBeenCalledOnce();
    expect(actions.on_reconnect).not.toHaveBeenCalled();
    fireEvent.click(primary);
    expect(actions.on_reconnect).toHaveBeenCalledOnce();
    expect(mocks.reconnect).toHaveBeenCalledOnce();
    expect(mocks.unmount).not.toHaveBeenCalled();
  });

  it.each([
    { source: "known terminal", missing: session },
    { source: "saved session without a terminal ID", missing: { ...session, view_id: undefined, terminal_id: undefined } },
  ])("bounds a missing session's fallback canvas and dismisses without a network request ($source)", ({ missing }) => {
    const actions = { ...props(), session: missing, on_dismiss: vi.fn() };
    render(<SessionViewSurface {...actions} phase="disconnected" ended_message="Session no longer exists" />);
    const canvas = screen.getByLabelText("Terminal input").closest(".view-panes") as HTMLElement;
    expect(canvas.style.width).toBe("640px");
    expect(canvas.style.height).toBe("384px");
    const close = screen.getByRole("button", { name: "Close" });
    const controls = close.closest<HTMLElement>(".view-controls")!;
    expect(canvas.contains(controls)).toBe(false);
    expect(within(controls).getByRole("status").textContent).toBe("Session no longer exists");
    fireEvent.click(close);
    expect(actions.on_dismiss).toHaveBeenCalledOnce();
    expect(mocks.request).not.toHaveBeenCalled();
  });

  it("centers the entire split without clipping fractional cells or reconnecting panes", async () => {
    mocks.request.mockResolvedValue(split);
    const renderer = {
      setViewport: vi.fn(),
      observeCellDimensions: (measure: (cell: { width: number; height: number }) => void) => {
        measure({ width: 7.5, height: 16.2 });
        return () => {};
      },
    } as unknown as XtermRenderer;
    const actions = { ...props(), renderer };
    const mounted = render(<SessionViewSurface {...actions} center_canvas />);
    await waitFor(() => expect(screen.getAllByLabelText("Terminal input")).toHaveLength(2));
    const inputs = screen.getAllByLabelText("Terminal input");
    const viewport = inputs[0].closest<HTMLElement>(".view-viewport")!;
    const canvas = inputs[0].closest<HTMLElement>(".view-panes")!;
    const right = inputs[1].closest<HTMLElement>(".view-pane")!;
    expect(viewport.hasAttribute("data-centered")).toBe(true);
    expect(canvas.contains(right)).toBe(true);
    expect(canvas.style.width).toBe("600px");
    expect(canvas.style.height).toBe("389px");
    expect(right.style.width).toBe("293px");
    expect(right.style.left).toBe("307px");
    mounted.rerender(<SessionViewSurface {...actions} center_canvas={false} />);
    expect(viewport.hasAttribute("data-centered")).toBe(false);
    expect(screen.getAllByLabelText("Terminal input")).toEqual(inputs);
    expect(mocks.connect).toHaveBeenCalledOnce();
    expect(mocks.resize).not.toHaveBeenCalled();
    expect(mocks.unmount).not.toHaveBeenCalled();
  });

  it("uses server cell rectangles and keeps pane controls outside the canvas", async () => {
    mocks.request.mockResolvedValue(split);
    render(<SessionViewSurface {...props()} />);
    await waitFor(() => expect(screen.getAllByLabelText("Terminal input")).toHaveLength(2));
    const [left, right] = screen.getAllByLabelText("Terminal input").map((input) => input.closest<HTMLElement>(".view-pane")!);
    expect(left.style.height).toBe("384px");
    expect(right.style.height).toBe(left.style.height);
    expect(left.style.width).toBe("320px");
    expect(right.style.left).toBe("328px");
    expect(right.style.width).toBe("312px");
    expect(left.querySelector("button")).toBeNull();
    expect(right.querySelector("button")).toBeNull();
    expect(paneAction("Split right").closest(".view-viewport")).toBeNull();
    await waitFor(() => expect(mocks.connect).toHaveBeenCalledWith(expect.objectContaining({ terminal_id: "b" }),
      { resize_with_window: false, terminal_id: "b", focus_on_connect: false }));
  });

  it.each([
    ["pane.split_right", "horizontal"],
    ["pane.split_below", "vertical"],
  ] as const)("exposes %s to the palette and targets the focused pane", async (id, axis) => {
    mocks.request.mockResolvedValue(split);
    let commands: AppCommand[] = [];
    const register = (next: AppCommand[]) => { commands = next; };
    const actions = props();
    const mounted = render(<SessionViewSurface {...actions} on_pane_commands={register} />);
    await waitFor(() => expect(commands.find((command) => command.id === id)?.enabled).toBe(true));
    expect(searchCommands(commands, "split").slice(0, 2).map((command) => command.id))
      .toEqual(["pane.split_right", "pane.split_below"]);
    const second = screen.getAllByLabelText("Terminal input")[1];
    act(() => second.focus());
    // Opening the palette moves DOM focus away; retain the selected pane.
    act(() => second.blur());
    await act(async () => { await commands.find((command) => command.id === id)!.run(); });
    expect(mocks.request).toHaveBeenLastCalledWith(session.target, expect.objectContaining({ kind: "split", terminal_id: "b", axis }));
    mounted.rerender(<SessionViewSurface {...actions} phase="disconnected" on_pane_commands={register} />);
    await waitFor(() => expect(commands.find((command) => command.id === id)?.enabled).toBe(false));
    mounted.unmount();
    expect(commands).toEqual([]);
  });

  it("retains a failed split in notifications across successful background refreshes and retry", async () => {
    // Advance the refresh timeout without stopping jsdom's focus frames.
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    mocks.request.mockResolvedValueOnce(initial)
      .mockRejectedValueOnce(new Error("Could not spawn shell"))
      .mockResolvedValueOnce(initial)
      .mockResolvedValueOnce(split);
    await act(async () => { render(<SessionViewSurface {...props()} />); });
    await act(async () => { fireEvent.click(paneAction("Split right")); });
    expect(notifications.snapshot().entries).toMatchObject([{ title: { id: "pane.split_failed" }, message: "Could not spawn shell", occurrence_count: 1 }]);
    expect(screen.queryByRole("alert")).toBeNull();
    await act(async () => { vi.advanceTimersByTime(2000); });
    expect(notifications.snapshot().entries).toMatchObject([{ message: "Could not spawn shell", occurrence_count: 1 }]);
    await act(async () => { fireEvent.click(paneAction("Split right")); });
    expect(screen.queryByRole("alert")).toBeNull();
    expect(screen.getAllByTestId("terminal-surface")).toHaveLength(2);
  });

  it("splits without remounting the existing terminal", async () => {
    mocks.request.mockResolvedValueOnce(initial).mockResolvedValueOnce(split);
    render(<SessionViewSurface {...props()} />);
    await waitFor(() => expect(mocks.request).toHaveBeenCalledTimes(1));
    fireEvent.click(paneAction("Split right"));
    await waitFor(() => {
      expect(screen.getAllByTestId("terminal-surface")).toHaveLength(2);
      expect(mocks.mount).toHaveBeenCalledTimes(2);
    });
    expect(mocks.unmount).not.toHaveBeenCalled();
    expect(mocks.request).toHaveBeenLastCalledWith(session.target, expect.objectContaining({ kind: "split", terminal_id: "a", axis: "horizontal" }));
  });

  describe("moving a pane to a new session", () => {
    const prefix_settings = { document: { schema_version: 1 as const, overrides: [] }, bindings: new Map(), platform: "other" as const };
    const promoted: SessionView = {
      ...initial, session_id: "new-root", session_name: "New root", view_id: "new-view",
      layout: { kind: "terminal", terminal_id: "b" },
      panes: [{ ...initial.panes[0], terminal_id: "b" }], terminals: [terminal("b")],
    };

    async function startMove() {
      const user = userEvent.setup();
      let finish!: (view: SessionView) => void;
      let fail!: (error: Error) => void;
      const reply = new Promise<SessionView>((resolve, reject) => { finish = resolve; fail = reject; });
      mocks.request.mockResolvedValueOnce(split).mockReturnValueOnce(reply).mockResolvedValue({ ...initial, revision: "2" });
      const actions = props();
      render(<><button>Outside</button><SessionViewSurface {...actions} /></>);
      await waitFor(() => expect(screen.getAllByLabelText("Terminal input")).toHaveLength(2));
      const [first, second] = screen.getAllByLabelText("Terminal input");
      act(() => second.focus());
      act(() => screen.getByRole("button", { name: "Pane actions" }).focus());
      await user.keyboard("{Enter}");
      const menu = screen.getByRole("group", { name: "Pane actions" });
      expect(document.activeElement).toBe(menu);
      act(() => within(menu).getByRole("button", { name: "Move to new session" }).focus());
      await user.keyboard("{Enter}");
      expect(menu.isConnected).toBe(false);
      expect(mocks.request).toHaveBeenLastCalledWith(session.target, expect.objectContaining({ kind: "promote", terminal_id: "b" }));
      // Let any focus work from closing the menu run before the host replies.
      await act(() => new Promise<void>((done) => requestAnimationFrame(() => done())));
      return { actions, first, second, finish, fail };
    }

    it("remembers the new session and returns typing to the surviving pane after the layout refresh", async () => {
      const { actions, first, finish } = await startMove();
      await act(async () => finish(promoted));
      expect(actions.on_promoted).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({
        session_id: "new-root", terminal_id: "b", name: "New root",
      }));
      expect(screen.getByLabelText("Terminal input")).toBe(first);
      await waitFor(() => expect(document.activeElement).toBe(first));
    });

    it("returns typing to the original pane when the move fails", async () => {
      const { actions, second, fail } = await startMove();
      await act(async () => fail(new Error("Could not move pane")));
      expect(actions.on_promoted).not.toHaveBeenCalled();
      expect(notifications.snapshot().entries).toMatchObject([{ title: { id: "pane.promote_failed" } }]);
      await waitFor(() => expect(document.activeElement).toBe(second));
    });

    it("keeps the survivor usable when the source event beats the reply and the workspace save fails", async () => {
      const { actions, first, finish } = await startMove();
      actions.on_promoted.mockRejectedValueOnce(new Error("Could not write workspace"));
      act(() => publishSessionView({ session, attachment_id: "primary-owner", view: { ...initial, revision: "2" } }));
      await act(async () => finish(promoted));
      await waitFor(() => expect(document.activeElement).toBe(first));
      expect(screen.getAllByLabelText("Terminal input")).toHaveLength(1);
      expect(paneAction("Split right").disabled).toBe(false);
      expect(notifications.snapshot().entries).toMatchObject([{ title: { id: "pane.promote_save_failed" } }]);
    });

    it.each([false, true])("replaces the primary with the surviving pane when ownership changes before the reply=%s", async (early) => {
      const moved = { ...initial, session_id: "new-root", session_name: "New root", view_id: "new-view" };
      const survivor = { ...promoted, session_id: "root", session_name: "Root", view_id: "view", revision: "2" };
      let finish!: (view: SessionView) => void;
      const reply = new Promise<SessionView>((resolve) => { finish = resolve; });
      mocks.request.mockResolvedValueOnce(split).mockReturnValueOnce(reply)
        .mockImplementation(async (_, action) => action.session_id === "root" ? survivor : moved);
      const actions = props();
      const surface = (owner: SessionSummary) =>
        <SessionViewSurface {...actions} prefix_settings={prefix_settings} selected_session_key={sessionKey(session)} session={owner} />;
      const mounted = render(surface(session));
      await waitFor(() => expect(screen.getAllByLabelText("Terminal input")).toHaveLength(2));
      const input = screen.getAllByLabelText("Terminal input")[0];
      act(() => input.focus());
      fireEvent.keyDown(input, { key: "b", code: "KeyB", ctrlKey: true });
      fireEvent.keyDown(input, { key: "!", code: "Digit1", shiftKey: true });
      expect(mocks.request).toHaveBeenLastCalledWith(session.target, { kind: "promote", terminal_id: "a", name: null });
      if (early) mounted.rerender(surface({ ...session, session_id: moved.session_id, view_id: moved.view_id }));
      await act(async () => finish(moved));
      expect(actions.on_promoted).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ session_id: "new-root", terminal_id: "a" }));
      expect(actions.on_select_terminal).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({
        session_id: "root", terminal_id: "b", name: "Root", view_id: "view",
      }), true);
      expect(actions.onInput).not.toHaveBeenCalled();
    });

    it("hands off a background survivor without keeping a second hidden input for it", async () => {
      const other = { ...session, session_id: "other", view_id: "other-view" };
      const keys = new Set([sessionKey(session), sessionKey(other)]);
      let finish!: (view: SessionView) => void;
      const reply = new Promise<SessionView>((resolve) => { finish = resolve; });
      mocks.request.mockResolvedValueOnce(split).mockReturnValueOnce(reply)
        .mockResolvedValueOnce({ ...initial, session_id: other.session_id, view_id: other.view_id })
        .mockResolvedValue({ ...promoted, session_id: "root", session_name: "Root", view_id: "view", revision: "2" });
      const actions = props();
      const surface = (owner: SessionSummary) =>
        <SessionViewSurface {...actions} session={owner} open_session_keys={keys} />;
      const mounted = render(surface(session));
      await waitFor(() => expect(screen.getAllByLabelText("Terminal input")).toHaveLength(2));
      const [primary, survivor] = screen.getAllByLabelText("Terminal input");
      act(() => primary.focus());
      fireEvent.click(paneAction("Move to new session"));
      mounted.rerender(surface(other));
      expect(survivor.closest(".view-pane")?.hasAttribute("hidden")).toBe(true);
      // The new tab's primary shares the root input in this renderer mock.
      act(() => primary.focus());
      await act(async () => finish({ ...initial, session_id: "new-root", session_name: "New root", view_id: "new-view" }));
      expect(actions.on_select_terminal).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({
        session_id: "root", terminal_id: "b",
      }), false);
      expect(survivor.isConnected).toBe(false);
      expect(screen.getByLabelText("Terminal input")).toBe(primary);
      expect(document.activeElement).toBe(primary);
    });

    it("keeps the move shortcut idle when there is only one pane", async () => {
      const actions = props();
      mocks.request.mockResolvedValue(initial);
      render(<SessionViewSurface {...actions} prefix_settings={prefix_settings} />);
      await waitFor(() => expect(mocks.request).toHaveBeenCalledOnce());
      const input = screen.getByLabelText("Terminal input");
      act(() => input.focus());
      fireEvent.keyDown(input, { key: "b", code: "KeyB", ctrlKey: true });
      fireEvent.keyDown(input, { key: "!", code: "Digit1", shiftKey: true });
      expect(mocks.request).toHaveBeenCalledOnce();
      expect(actions.onInput).not.toHaveBeenCalled();
    });

    it.each(["success", "failure"])("preserves focus moved outside while waiting for a reply (%s)", async (result) => {
      const { first, finish, fail } = await startMove();
      const outside = screen.getByRole("button", { name: "Outside" });
      act(() => outside.focus());
      await act(async () => {
        if (result === "success") finish(promoted);
        else fail(new Error("Could not move pane"));
      });
      if (result === "success") expect(screen.getByLabelText("Terminal input")).toBe(first);
      await act(() => new Promise<void>((done) => requestAnimationFrame(() => done())));
      expect(document.activeElement).toBe(outside);
    });
  });

  it.each([
    ["Split right", "horizontal"],
    ["Split below", "vertical"],
  ] as const)("reveals the new pane when clicking %s from a zoomed pane", async (label, axis) => {
    mocks.attachment_state = { ...initialAttachmentState(), phase: "attached", session: { ...session, terminal_id: "c" } };
    const expanded: SessionView = {
      ...split, revision: "3", panes: [split.panes[0], { terminal_id: "b", left: 41, top: 0, columns: 19, rows: 24 }, { terminal_id: "c", left: 61, top: 0, columns: 19, rows: 24 }],
      layout: { kind: "split", axis: "horizontal", children: [
        { kind: "terminal", terminal_id: "a" },
        { kind: "split", axis, children: [{ kind: "terminal", terminal_id: "b" }, { kind: "terminal", terminal_id: "c" }] },
      ] },
      terminals: [...split.terminals, terminal("c")],
    };
    mocks.request.mockResolvedValueOnce(split).mockResolvedValue(expanded);
    render(<SessionViewSurface {...props()} prefix_settings={{ document: { schema_version: 1, overrides: [] }, bindings: new Map(), platform: "other" }} />);
    await waitFor(() => expect(screen.getAllByLabelText("Terminal input")).toHaveLength(2));
    const [first, second] = screen.getAllByLabelText("Terminal input");
    act(() => second.focus());
    fireEvent.keyDown(second, { key: "b", code: "KeyB", ctrlKey: true });
    fireEvent.keyDown(second, { key: "z", code: "KeyZ" });
    await waitFor(() => expect(first.closest<HTMLElement>(".view-pane")?.style.visibility).toBe("hidden"));
    const split_button = paneAction(label);
    // The shared view can render before this owner's command settles.
    await waitFor(() => expect(split_button.disabled).toBe(false));
    await act(() => new Promise<void>((done) => requestAnimationFrame(() => done())));
    expect(document.activeElement).toBe(screen.getByRole("group", { name: "Pane actions" }));
    fireEvent.click(split_button);
    await waitFor(() => expect(screen.getAllByLabelText("Terminal input")).toHaveLength(3));
    await waitFor(() => expect(document.activeElement).toBe(screen.getAllByLabelText("Terminal input")[2]));
    expect(mocks.request).toHaveBeenLastCalledWith(session.target, expect.objectContaining({ kind: "split", terminal_id: "b", axis }));
    for (const input of screen.getAllByLabelText("Terminal input")) {
      expect(input.closest<HTMLElement>(".view-pane")?.style.visibility).toBe("visible");
    }
    expect(mocks.unmount).not.toHaveBeenCalled();
  });

  it("shows the exit reason and Close only when the ended split has focus", async () => {
    mocks.request.mockResolvedValueOnce(split).mockResolvedValue({ ...initial, revision: "2" });
    const renderer = {
      ...secondary_renderer, setViewport: vi.fn(), observeCellDimensions: () => () => {},
      liveCursorRect: () => new DOMRect(-100, 80, 8, 16),
    } as unknown as XtermRenderer;
    const actions = { ...props(), input_owned: true, on_dismiss: vi.fn(), renderer };
    const mounted = render(<SessionViewSurface {...actions} />);
    await waitFor(() => expect(screen.getAllByLabelText("Terminal input")).toHaveLength(2));
    const [primary, secondary] = screen.getAllByLabelText("Terminal input");
    act(() => secondary.focus());
    mocks.attachment_state = {
      ...initialAttachmentState(), session: { ...session, terminal_id: "b" },
      phase: "ended", message: { id: "attachment.exit_code", values: { code: 17 } },
    };
    mounted.rerender(<SessionViewSurface {...actions} />);
    const controls = within(mounted.container.querySelector<HTMLElement>(".view-controls")!);
    const reason = controls.getByRole("status");
    expect(reason.textContent).toBe("Exit code 17");
    expect(reason.title).toBe("Session ended with exit code 17.");
    expect(controls.getByRole("button", { name: "Close" }).getAttribute("aria-keyshortcuts")).toBe("Enter");
    expect(controls.queryByRole("button", { name: /^(Take|Release) input$/ })).toBeNull();

    act(() => primary.focus());
    expect(controls.queryByRole("button", { name: "Close" })).toBeNull();
    expect(controls.queryByRole("status")).toBeNull();
    expect(controls.getByRole<HTMLButtonElement>("button", { name: "Release input" }).disabled).toBe(false);
    expect(mocks.unmount).not.toHaveBeenCalled();

    act(() => secondary.focus());
    expect(controls.getByRole("status").textContent).toBe("Exit code 17");
    const viewport = primary.closest<HTMLElement>(".view-viewport")!;
    Object.defineProperties(viewport, { clientWidth: { value: 400 }, clientHeight: { value: 420 } });
    viewport.scrollLeft = 100;
    primary.closest<HTMLElement>(".view-pane")!.getBoundingClientRect = () => new DOMRect(-100, 0, 640, 384);
    fireEvent.click(controls.getByRole("button", { name: "Close" }));
    await waitFor(() => expect(screen.getByLabelText("Terminal input")).toBe(primary));
    await waitFor(() => expect(document.activeElement).toBe(primary));
    expect(viewport.scrollLeft).toBeLessThan(100);
    expect(actions.on_dismiss).not.toHaveBeenCalled();
    expect(actions.on_select_terminal).not.toHaveBeenCalled();
  });

  it("closes exited splits individually and restores layout actions after the last dismissal", async () => {
    const surviving = { ...initial, revision: "2" };
    mocks.request.mockResolvedValueOnce(three).mockResolvedValue(surviving);
    const commands = vi.fn<(commands: AppCommand[]) => void>();
    const canSplit = () => commands.mock.lastCall?.[0].find((command) => command.id === "pane.split_right")?.enabled;
    const actions = { ...props(), on_dismiss: vi.fn(), on_view: vi.fn(), on_pane_commands: commands };
    render(<SessionViewSurface {...actions} />);
    await waitFor(() => expect(screen.getAllByLabelText("Terminal input")).toHaveLength(3));
    const [first, middle, last] = screen.getAllByLabelText("Terminal input");
    act(() => middle.focus());
    mocks.attachment_state = { ...initialAttachmentState(), phase: "ended" };
    act(() => publishSessionView({ session, attachment_id: "primary-owner", view: surviving }));
    expect(canSplit()).toBe(false);
    fireEvent.click(screen.getByRole("button", { name: "Close" }));
    await waitFor(() => expect(middle.isConnected).toBe(false));
    // Keep the original renderer with its final output, even though the daemon now reports only A.
    const remaining = screen.getAllByRole("textbox", { name: "Terminal input" });
    expect(remaining).toHaveLength(2);
    expect(remaining[0]).toBe(first);
    expect(remaining[1]).toBe(last);
    expect(actions.on_view).toHaveBeenLastCalledWith(session, surviving);
    expect(canSplit()).toBe(false);
    act(() => last.focus());
    fireEvent.click(screen.getByRole("button", { name: "Close" }));
    await waitFor(() => expect(screen.getByLabelText("Terminal input")).toBe(first));
    await waitFor(() => expect(document.activeElement).toBe(first));
    expect(canSplit()).toBe(true);
    expect(actions.on_dismiss).not.toHaveBeenCalled();
    expect(actions.on_select_terminal).not.toHaveBeenCalled();
    expect(mocks.input).not.toHaveBeenCalled();
  });

  it.each(["primary", "secondary"])("keeps the other exited screen after closing the %s and closes the tab only after both", async (first) => {
    mocks.request.mockResolvedValueOnce(split).mockResolvedValue(null);
    const actions = { ...props(), on_dismiss: vi.fn() };
    const mounted = render(<SessionViewSurface {...actions} />);
    await waitFor(() => expect(screen.getAllByLabelText("Terminal input")).toHaveLength(2));
    const [primary, secondary] = screen.getAllByLabelText("Terminal input");
    const [closing, remaining] = first === "primary" ? [primary, secondary] : [secondary, primary];
    act(() => closing.focus());
    mocks.attachment_state = { ...initialAttachmentState(), session: { ...session, terminal_id: "b" }, phase: "ended" };
    mounted.rerender(<SessionViewSurface {...actions} phase="ended" />);
    fireEvent.click(screen.getByRole("button", { name: "Close" }));
    await waitFor(() => expect(document.activeElement).toBe(remaining));
    expect(screen.getByRole("textbox", { name: "Terminal input" })).toBe(remaining);
    expect(actions.on_dismiss).not.toHaveBeenCalled();
    expect(actions.on_select_terminal).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Close" }));
    await waitFor(() => expect(actions.on_dismiss).toHaveBeenCalledOnce());
  });

  it("retains the ended pane until dismissed, then transfers the survivor", async () => {
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    mocks.request.mockResolvedValueOnce(split).mockResolvedValue({ ...initial, revision: "2", layout: { kind: "terminal", terminal_id: "b" }, panes: [{ terminal_id: "b", left: 0, top: 0, columns: 80, rows: 24 }], terminals: [terminal("b")] });
    let finish_detach!: () => void;
    mocks.detach.mockImplementationOnce(() => new Promise<void>((resolve) => { finish_detach = resolve; }));
    const actions = props();
    let mounted!: ReturnType<typeof render>;
    await act(async () => { mounted = render(<SessionViewSurface {...actions} />); });
    expect(screen.getAllByTestId("terminal-surface")).toHaveLength(2);
    await act(async () => { vi.advanceTimersByTime(2000); });
    expect(mocks.detach).not.toHaveBeenCalled();
    expect(screen.getAllByTestId("terminal-surface")).toHaveLength(2);
    expect(screen.queryByRole("button", { name: "Close" })).toBeNull();
    mounted.rerender(<SessionViewSurface {...actions} phase="ended" />);
    await act(async () => { fireEvent.click(screen.getByRole("button", { name: "Close" })); });
    expect(mocks.detach).toHaveBeenCalled();
    expect(actions.on_select_terminal).not.toHaveBeenCalled();
    await act(async () => { finish_detach(); });
    expect(actions.on_select_terminal).toHaveBeenCalledWith(expect.objectContaining({ terminal_id: "b" }));
  });

  it("waits for dismissal before opening the surviving terminal after exit", async () => {
    mocks.request.mockResolvedValueOnce({ ...initial, layout: { kind: "terminal", terminal_id: "b" }, panes: [{ terminal_id: "b", left: 0, top: 0, columns: 80, rows: 24 }], terminals: [terminal("b")] });
    const actions = props();
    render(<SessionViewSurface {...actions} phase="ended" />);
    expect(actions.on_select_terminal).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Close" }));
    await waitFor(() => expect(actions.on_select_terminal).toHaveBeenCalledWith(expect.objectContaining({ session_id: "root", terminal_id: "b" })));
  });
  it("routes prefix input and split commands to the focused pane without remounting", async () => {
    mocks.request.mockResolvedValue(split);
    const actions = props();
    render(<SessionViewSurface {...actions} prefix_settings={{ document: { schema_version: 1, overrides: [] }, bindings: new Map(), platform: "macos" }} />);
    await waitFor(() => expect(screen.getAllByLabelText("Terminal input")).toHaveLength(2));
    const [first, second] = screen.getAllByLabelText("Terminal input");
    act(() => first.focus());
    fireEvent.keyDown(first, { key: "b", code: "KeyB", ctrlKey: true });
    expect(screen.getByText("Ctrl+B", { selector: "strong" })).toBeTruthy();
    fireEvent.keyDown(first, { key: "ArrowRight", code: "ArrowRight" });
    await waitFor(() => expect(document.activeElement).toBe(second));
    fireEvent.keyDown(second, { key: "b", code: "KeyB", ctrlKey: true });
    fireEvent.keyDown(second, { key: "b", code: "KeyB", ctrlKey: true });
    expect(mocks.input).toHaveBeenCalledExactlyOnceWith(new Uint8Array([2]));
    expect(actions.onInput).not.toHaveBeenCalled();
    fireEvent.keyDown(second, { key: "b", code: "KeyB", ctrlKey: true });
    fireEvent.keyDown(second, { key: "v", code: "KeyV" });
    await waitFor(() => expect(mocks.request).toHaveBeenLastCalledWith(session.target, expect.objectContaining({ kind: "split", terminal_id: "b" })));
    expect(mocks.unmount).not.toHaveBeenCalled();
  });

  it.each(["menu", "palette"])("zooms the selected split via the %s with no prefix and restores its focus after confirmation", async (source) => {
    mocks.request.mockResolvedValue(split);
    mocks.zoom.mockResolvedValueOnce(undefined);
    const actions = props();
    const commands = vi.fn<(commands: AppCommand[]) => void>();
    const zoom = () => commands.mock.lastCall![0].find((command) => command.id === "pane.zoom")!;
    render(<SessionViewSurface {...actions} on_pane_commands={commands}
      prefix_settings={{ document: { schema_version: 1, overrides: [], prefix: { key: null, bindings: [] } }, bindings: new Map(), platform: "other" }} />);
    await waitFor(() => expect(screen.getAllByLabelText("Terminal input")).toHaveLength(2));
    const [first, second] = screen.getAllByLabelText("Terminal input");
    const primary = first.closest<HTMLElement>(".view-pane")!;
    act(() => second.focus());
    expect(zoom()).toMatchObject({ title: "Zoom pane", enabled: true, focusTerminalAfterRun: false });
    if (source === "menu") {
      const button = paneAction("Zoom pane");
      act(() => button.focus());
      fireEvent.click(button);
    } else {
      act(() => second.blur());
      act(() => { void zoom().run(); });
    }
    expect(mocks.zoom).toHaveBeenCalledExactlyOnceWith("b");
    expect(primary.style.visibility).toBe("visible");
    expect(screen.queryByRole("button", { name: "Restore panes" })).toBeNull();
    expect(zoom().enabled).toBe(false);

    act(() => publishSessionView({ session, attachment_id: "primary-owner", view: { ...split, revision: "2", zoomed_terminal_id: "b" } }));
    await waitFor(() => expect(zoom()).toMatchObject({ title: "Restore panes", enabled: true }));
    expect(primary.style.visibility).toBe("hidden");
    const restore = screen.getByRole<HTMLButtonElement>("button", { name: "Restore panes" });
    expect(restore.closest(".control-popover")).toBeNull();
    if (source === "menu") {
      const menu = screen.getByRole("button", { name: "Pane actions" });
      if (menu.getAttribute("aria-expanded") !== "true") fireEvent.click(menu);
      expect(screen.getAllByRole("button", { name: "Restore panes" })).toEqual([restore]);
      expect(screen.queryByRole("button", { name: "Zoom pane" })).toBeNull();
      act(() => restore.focus());
      fireEvent.click(restore);
    } else {
      act(() => second.blur());
      await act(async () => { await zoom().run(); });
    }
    await waitFor(() => expect(document.activeElement).toBe(second));
    expect(mocks.zoom.mock.calls).toEqual([["b"], [null]]);
    expect(primary.style.visibility).toBe("visible");
    expect(zoom()).toMatchObject({ title: "Zoom pane", enabled: true });
    expect(screen.queryByRole("button", { name: "Restore panes" })).toBeNull();
    expect(actions.onInput).not.toHaveBeenCalled();
    expect(mocks.input).not.toHaveBeenCalled();
    expect(mocks.detach).not.toHaveBeenCalled();
    expect(mocks.unmount).not.toHaveBeenCalled();
  });

  it("does not pull focus away from the tab strip on a late zoom acknowledgement", async () => {
    mocks.request.mockResolvedValue(split);
    mocks.zoom.mockResolvedValueOnce(undefined);
    render(<><button role="tab">Another shell</button><SessionViewSurface {...props()} /></>);
    await waitFor(() => expect(screen.getAllByLabelText("Terminal input")).toHaveLength(2));
    const tab = screen.getByRole("tab");
    fireEvent.click(paneAction("Zoom pane"));
    act(() => tab.focus());
    act(() => publishSessionView({ session, attachment_id: "primary-owner", view: {
      ...split, revision: "2", zoomed_terminal_id: "a",
    } }));
    await screen.findByRole("button", { name: "Restore panes" });
    await act(async () => new Promise<void>((resolve) => requestAnimationFrame(() => resolve())));
    expect(document.activeElement).toBe(tab);
  });

  it("does not offer zoom for a single pane", async () => {
    mocks.request.mockResolvedValue(initial);
    const commands = vi.fn<(commands: AppCommand[]) => void>();
    render(<SessionViewSurface {...props()} on_pane_commands={commands} />);
    await waitFor(() => expect(commands.mock.lastCall?.[0].find((command) => command.id === "pane.split_right")?.enabled).toBe(true));
    expect(commands.mock.lastCall![0].find((command) => command.id === "pane.zoom")?.enabled).toBe(false);
    fireEvent.click(screen.getByRole("button", { name: "Pane actions" }));
    expect(screen.queryByRole<HTMLButtonElement>("button", { name: "Zoom pane" })?.disabled).not.toBe(false);
    expect(screen.queryByRole("button", { name: "Restore panes" })).toBeNull();
    expect(mocks.zoom).not.toHaveBeenCalled();
  });

  it("takes resize control explicitly from the selected pane and leaves its input and geometry alone", async () => {
    const acquire = observeLayout(false);
    mocks.request.mockResolvedValue(split);
    const dispatch = vi.fn();
    const commands = vi.fn<(commands: AppCommand[]) => void>();
    const actions = props();
    render(<PickerSurface {...actions} on_command={dispatch} on_pane_commands={commands} />);
    await waitFor(() => expect(screen.getAllByLabelText("Terminal input")).toHaveLength(2));
    const second = screen.getAllByLabelText("Terminal input")[1];
    act(() => second.focus());
    expect(paneAction("Zoom pane").disabled).toBe(true);
    const resize = commands.mock.lastCall![0].filter((item) => item.id.startsWith("pane.resize_"));
    expect(resize).toHaveLength(4);
    for (const item of resize) expect(item).toMatchObject({ enabled: false, disabledReason: "Layout → Take resize control" });
    const take = paneAction("Take resize control");
    act(() => take.focus());
    expect(dispatch).not.toHaveBeenCalled();
    fireEvent.click(take);
    expect(dispatch).toHaveBeenCalledExactlyOnceWith(COMMAND_IDS.toggleResizeControl, {
      session_key: sessionKey(session), acquire_resize_control: true,
    });
    expect(screen.queryByRole("group", { name: "Pane actions" })).toBeNull();
    await waitFor(() => expect(document.activeElement).toBe(second));
    expect(acquire).not.toHaveBeenCalled();
    expect(mocks.zoom).not.toHaveBeenCalled();
    expect(mocks.resize).not.toHaveBeenCalled();
    expect(mocks.input).not.toHaveBeenCalled();
  });

  it("offers a separate Restore panes action only after this window gains resize control", async () => {
    let owned = false;
    const acquire = observeLayout(false, () => owned);
    mocks.request.mockResolvedValue({ ...split, zoomed_terminal_id: "b" });
    const dispatch = vi.fn();
    render(<SessionViewSurface {...props()} on_command={dispatch} />);
    const zoomed = await screen.findByText("Pane zoomed");
    const button = screen.getByRole("button", { name: "Pane actions" });
    expect(button.contains(zoomed)).toBe(true);
    expect(button.getAttribute("aria-description")).toContain("Pane 2 of 2");
    expect(button.title).toContain("Take resize control to restore panes");
    expect(screen.queryByRole("button", { name: "Restore panes" })).toBeNull();
    fireEvent.click(button);
    expect(dispatch).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Take resize control" }));
    expect(dispatch).toHaveBeenCalledExactlyOnceWith(COMMAND_IDS.toggleResizeControl, {
      session_key: sessionKey(session), acquire_resize_control: true,
    });
    expect(screen.queryByRole("button", { name: "Restore panes" })).toBeNull();
    fireEvent.click(button);
    act(() => screen.getByRole("button", { name: "Take resize control" }).focus());
    act(() => { owned = true; publishLayoutOwnerChange(); });
    expect(document.activeElement).toBe(screen.getByRole("group", { name: "Pane actions" }));
    expect(screen.queryByRole("button", { name: "Take resize control" })).toBeNull();
    expect(screen.queryByText("Pane zoomed")).toBeNull();
    expect(screen.getByRole("button", { name: "Pane actions" })).toBe(button);
    const restore = screen.getByRole<HTMLButtonElement>("button", { name: "Restore panes" });
    expect(restore.disabled).toBe(false);
    expect(mocks.zoom).not.toHaveBeenCalled();
    expect(acquire).not.toHaveBeenCalled();
    act(() => { owned = false; publishLayoutOwnerChange(); });
    expect(restore.isConnected).toBe(false);
    expect(screen.getByText("Pane zoomed")).toBeTruthy();
    expect(mocks.zoom).not.toHaveBeenCalled();
  });

  it("reflects remote zoom without taking resize control from the owner", async () => {
    const acquire = observeLayout();
    mocks.request.mockResolvedValue(split);
    const commands = vi.fn<(commands: AppCommand[]) => void>();
    const zoom = () => commands.mock.lastCall![0].find((command) => command.id === "pane.zoom");
    render(<SessionViewSurface {...props()} on_pane_commands={commands} on_command={vi.fn()} />);
    await waitFor(() => expect(screen.getAllByLabelText("Terminal input")).toHaveLength(2));
    const [first] = screen.getAllByLabelText("Terminal input");
    expect(paneAction("Zoom pane").disabled).toBe(true);
    const menu = screen.getByRole("group", { name: "Pane actions" });
    expect(within(menu).getByText(/current owner must release/)).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Take resize control" })).toBeNull();
    expect(zoom()).toMatchObject({ title: "Zoom pane", enabled: false });
    act(() => publishSessionView({ session, attachment_id: "observer", view: { ...split, revision: "2", zoomed_terminal_id: "b" } }));
    const trigger = screen.getByRole("button", { name: "Pane actions" });
    expect(trigger.textContent).toBe("Pane zoomed");
    expect(trigger.title).toMatch(/current owner must release/);
    expect(trigger.getAttribute("aria-description")).toContain("Pane zoomed");
    expect(screen.queryByRole("button", { name: "Restore panes" })).toBeNull();
    expect(zoom()).toMatchObject({ title: "Restore panes", enabled: false });
    fireEvent.click(trigger);
    expect(screen.getByText(/current owner must release/)).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Take resize control" })).toBeNull();
    expect(first.closest<HTMLElement>(".view-pane")?.style.visibility).toBe("hidden");
    act(() => publishSessionView({ session, attachment_id: "observer", view: { ...split, revision: "3" } }));
    expect(screen.queryByText("Pane zoomed")).toBeNull();
    expect(screen.queryByRole("button", { name: "Restore panes" })).toBeNull();
    expect(first.closest<HTMLElement>(".view-pane")?.style.visibility).toBe("visible");
    expect(acquire).not.toHaveBeenCalled();
    expect(mocks.zoom).not.toHaveBeenCalled();
  });

  it("zooms through the resize owner and moves panes through revision-checked layouts without remounting", async () => {
    mocks.request.mockResolvedValue(split);
    render(<SessionViewSurface {...props()} prefix_settings={{ document: { schema_version: 1, overrides: [] }, bindings: new Map(), platform: "other" }} />);
    await waitFor(() => expect(screen.getAllByLabelText("Terminal input")).toHaveLength(2));
    const [first, second] = screen.getAllByLabelText("Terminal input");
    act(() => first.focus());
    const prefix = () => fireEvent.keyDown(first, { key: "b", code: "KeyB", ctrlKey: true });
    prefix(); fireEvent.keyDown(first, { key: "z", code: "KeyZ" });
    await waitFor(() => expect(second.closest<HTMLElement>(".view-pane")?.style.visibility).toBe("hidden"));
    expect(mocks.zoom).toHaveBeenLastCalledWith("a");
    expect(first.closest<HTMLElement>(".view-pane")?.style.width).toBe("640px");
    expect(first.closest<HTMLElement>(".view-pane")?.style.height).toBe("384px");
    prefix(); fireEvent.keyDown(first, { key: "z", code: "KeyZ" });
    await waitFor(() => expect(second.closest<HTMLElement>(".view-pane")?.style.visibility).toBe("visible"));
    expect(mocks.zoom).toHaveBeenLastCalledWith(null);
    expect(first.closest<HTMLElement>(".view-pane")?.style.width).toBe("320px");
    prefix(); fireEvent.keyDown(first, { key: "m", code: "KeyM" });
    fireEvent.keyDown(first, { key: "ArrowRight", code: "ArrowRight" });
    await waitFor(() => expect(mocks.request).toHaveBeenLastCalledWith(session.target, {
      kind: "update", session_id: "root", expected_revision: "3",
      layout: { kind: "split", axis: "horizontal", children: [{ kind: "terminal", terminal_id: "b" }, { kind: "terminal", terminal_id: "a" }] },
    }));
    expect(mocks.unmount).not.toHaveBeenCalled();
  });

  it("renders shared zoom at full canvas size, selects the zoomed pane, and keeps hidden terminals mounted", async () => {
    mocks.request.mockResolvedValue({ ...split, zoomed_terminal_id: "b" });
    const actions = props();
    render(<SessionViewSurface {...actions} />);
    await waitFor(() => expect(screen.getAllByLabelText("Terminal input")).toHaveLength(2));
    const [first, second] = screen.getAllByLabelText("Terminal input");
    await waitFor(() => expect(document.activeElement).toBe(second));
    expect(first.closest<HTMLElement>(".view-pane")?.style.visibility).toBe("hidden");
    expect(second.closest<HTMLElement>(".view-pane")?.style).toMatchObject({ left: "0px", top: "0px", width: "640px", height: "384px", visibility: "visible" });
    mocks.mounted_inputs[0](new Uint8Array([97]));
    mocks.mounted_inputs[1](new Uint8Array([98]));
    expect(actions.onInput).not.toHaveBeenCalled();
    expect(mocks.input).toHaveBeenCalledExactlyOnceWith(new Uint8Array([98]));
    act(() => publishSessionView({ session, attachment_id: "primary-owner", view: split }));
    expect(first.closest<HTMLElement>(".view-pane")?.style.visibility).toBe("visible");
    expect(second.closest<HTMLElement>(".view-pane")?.style).toMatchObject({ left: "328px", width: "312px" });
    expect(mocks.mount).toHaveBeenCalledTimes(2);
    expect(mocks.unmount).not.toHaveBeenCalled();
    expect(mocks.detach).not.toHaveBeenCalled();
  });

  it.each(["live", "scrollback", "tab"])("keeps the prompt visible across shared zoom and restore while respecting %s", async (mode) => {
    mocks.request.mockResolvedValue(split);
    render(<><button role="tab">Build</button><SessionViewSurface {...props()} /></>);
    await waitFor(() => expect(screen.getAllByLabelText("Terminal input")).toHaveLength(2));
    const [left, right] = screen.getAllByLabelText("Terminal input");
    const tab = screen.getByRole("tab");
    const pane = right.closest<HTMLElement>(".view-pane")!;
    const viewport = right.closest<HTMLElement>(".view-viewport")!;
    let offset = 180;
    Object.defineProperties(viewport, {
      clientWidth: { value: 460 }, clientHeight: { value: 400 },
      scrollLeft: { get: () => offset, set: (x: number) => { offset = Math.min(180, Math.max(0, x)); } },
    });
    viewport.getBoundingClientRect = () => new DOMRect(0, 0, 460, 400);
    pane.getBoundingClientRect = () => new DOMRect(parseFloat(pane.style.left) - offset, 0, parseFloat(pane.style.width), 384);
    const update = async (revision: string, zoomed_terminal_id: string | null) => {
      secondary_renderer.liveCursorRect.mockReturnValueOnce(mode === "scrollback" ? undefined
        : new DOMRect((zoomed_terminal_id ? 0 : 328) - offset, 80, 8, 16));
      act(() => publishSessionView({ session, attachment_id: "primary-owner", view: { ...split, revision, zoomed_terminal_id } }));
      await act(async () => new Promise<void>((resolve) => requestAnimationFrame(() => resolve())));
      secondary_renderer.liveCursorRect.mockReset();
      expect(document.activeElement).toBe(mode === "tab" ? tab : right);
    };
    act(() => (mode === "tab" ? tab : left).focus());
    await update("2", "b");
    expect(offset).toBe(mode === "live" ? 0 : 180);
    offset = 100;
    await update("3", "b");
    expect(offset).toBe(100);
    await update("4", null);
    expect(offset).toBe(mode === "live" ? 180 : 100);
    expect(secondary_renderer.jumpToLatestOutput).not.toHaveBeenCalled();
    expect(mocks.resize).not.toHaveBeenCalled();
    expect(mocks.zoom).not.toHaveBeenCalled();
  });

  it("keeps tab focus when restoring a zoomed split until a command requests focus in its visible pane", async () => {
    mocks.request.mockResolvedValue({ ...split, zoomed_terminal_id: "b" });
    const actions = props();
    const surface = (focus = false) => <>
      <button role="tab">Build</button>
      <SessionViewSurface {...actions}
        focus_request={focus ? { session_key: sessionKey(session), terminal_id: null } : null} />
    </>;
    const mounted = render(surface());
    const tab = screen.getByRole("tab");
    tab.focus();
    await waitFor(() => expect(screen.getAllByLabelText("Terminal input")).toHaveLength(2));
    await act(async () => new Promise<void>((resolve) => requestAnimationFrame(() => resolve())));
    expect(document.activeElement).toBe(tab);
    mounted.rerender(surface(true));
    await waitFor(() => expect(document.activeElement).toBe(screen.getAllByLabelText("Terminal input")[1]));
    expect(mocks.zoom).not.toHaveBeenCalled();
  });

  it("waits for shared unzoom before changing focus", async () => {
    mocks.request.mockResolvedValue({ ...split, zoomed_terminal_id: "b" });
    mocks.zoom.mockResolvedValue(undefined);
    render(<SessionViewSurface {...props()} prefix_settings={{ document: { schema_version: 1, overrides: [] }, bindings: new Map(), platform: "other" }} />);
    await waitFor(() => expect(screen.getAllByLabelText("Terminal input")).toHaveLength(2));
    const [first, second] = screen.getAllByLabelText("Terminal input");
    await waitFor(() => expect(document.activeElement).toBe(second));
    fireEvent.keyDown(second, { key: "b", code: "KeyB", ctrlKey: true });
    fireEvent.keyDown(second, { key: "ArrowLeft", code: "ArrowLeft" });
    expect(mocks.zoom).toHaveBeenCalledExactlyOnceWith(null);
    expect(document.activeElement).toBe(second);
    expect(first.closest<HTMLElement>(".view-pane")?.style.visibility).toBe("hidden");
    act(() => publishSessionView({ session, attachment_id: "primary-owner", view: { ...split, revision: "9" } }));
    await waitFor(() => expect(document.activeElement).toBe(first));
    expect(first.closest<HTMLElement>(".view-pane")?.style.visibility).toBe("visible");
    expect(mocks.unmount).not.toHaveBeenCalled();
  });

  it("shows unsupported-server failures without applying local zoom", async () => {
    mocks.request.mockResolvedValue(split);
    mocks.zoom.mockRejectedValue(new Error("This server does not support pane zoom. Upgrade ctmuxd to use it."));
    render(<SessionViewSurface {...props()} prefix_settings={{ document: { schema_version: 1, overrides: [] }, bindings: new Map(), platform: "other" }} />);
    await waitFor(() => expect(screen.getAllByLabelText("Terminal input")).toHaveLength(2));
    const [first, second] = screen.getAllByLabelText("Terminal input");
    act(() => first.focus());
    fireEvent.keyDown(first, { key: "b", code: "KeyB", ctrlKey: true });
    fireEvent.keyDown(first, { key: "z", code: "KeyZ" });
    await waitFor(() => expect(notifications.snapshot().entries[0]?.message).toContain("does not support pane zoom"));
    expect(second.closest<HTMLElement>(".view-pane")?.style.visibility).toBe("visible");
    expect(first.closest<HTMLElement>(".view-pane")?.style.width).toBe("320px");
    expect(mocks.unmount).not.toHaveBeenCalled();
  });

  it("ignores older view broadcasts from another pane attachment", async () => {
    mocks.request.mockResolvedValue(split);
    render(<SessionViewSurface {...props()} />);
    await waitFor(() => expect(screen.getAllByLabelText("Terminal input")).toHaveLength(2));
    const [first, second] = screen.getAllByLabelText("Terminal input");
    act(() => {
      publishSessionView({ session, attachment_id: "primary-owner", view: { ...split, revision: "9007199254740994", zoomed_terminal_id: "b" } });
      publishSessionView({ session, attachment_id: "secondary", view: { ...split, revision: "9007199254740993" } });
    });
    expect(first.closest<HTMLElement>(".view-pane")?.style.visibility).toBe("hidden");
    expect(second.closest<HTMLElement>(".view-pane")?.style.width).toBe("640px");
    expect(mocks.unmount).not.toHaveBeenCalled();
  });

  it("keeps shared zoom and focus when resize ownership is unavailable", async () => {
    stop_control();
    mocks.request.mockResolvedValue({ ...split, zoomed_terminal_id: "b" });
    render(<SessionViewSurface {...props()} prefix_settings={{ document: { schema_version: 1, overrides: [] }, bindings: new Map(), platform: "other" }} />);
    await waitFor(() => expect(screen.getAllByLabelText("Terminal input")).toHaveLength(2));
    const [first, second] = screen.getAllByLabelText("Terminal input");
    await waitFor(() => expect(document.activeElement).toBe(second));
    fireEvent.keyDown(second, { key: "b", code: "KeyB", ctrlKey: true });
    fireEvent.keyDown(second, { key: "ArrowLeft", code: "ArrowLeft" });
    await waitFor(() => expect(notifications.snapshot().entries[0]?.message).toEqual({ id: "pane.zoom_control_required" }));
    expect(mocks.zoom).not.toHaveBeenCalled();
    expect(document.activeElement).toBe(second);
    expect(first.closest<HTMLElement>(".view-pane")?.style.visibility).toBe("hidden");
  });

  it.each(["focus", "move"])("cancels a %s across a divider changed while restoring zoom", async (action) => {
    mocks.request.mockResolvedValue({ ...split, zoomed_terminal_id: "a" });
    mocks.zoom.mockImplementation(async () => {
      publishSessionView({ session, attachment_id: "primary-owner", view: { ...split, revision: "9" } });
      publishSessionView({ session, attachment_id: "secondary", view: {
        ...split, revision: "10",
        layout: { kind: "split", axis: "horizontal", children: ["a", "c", "b"].map((terminal_id) => ({ kind: "terminal", terminal_id })) },
        panes: [split.panes[0], { ...split.panes[1], terminal_id: "c", columns: 19 }, { ...split.panes[1], left: 61, columns: 19 }],
        terminals: [...split.terminals, terminal("c")],
      } });
    });
    render(<SessionViewSurface {...props()} prefix_settings={{ document: { schema_version: 1, overrides: [] }, bindings: new Map(), platform: "other" }} />);
    await waitFor(() => expect(screen.getAllByLabelText("Terminal input")).toHaveLength(2));
    const [first] = screen.getAllByLabelText("Terminal input");
    await waitFor(() => expect(document.activeElement).toBe(first));
    mocks.request.mockClear();
    fireEvent.keyDown(first, { key: "b", code: "KeyB", ctrlKey: true });
    if (action === "move") fireEvent.keyDown(first, { key: "m", code: "KeyM" });
    fireEvent.keyDown(first, { key: "ArrowRight", code: "ArrowRight" });
    await waitFor(() => expect(screen.getAllByLabelText("Terminal input")).toHaveLength(3));
    await act(async () => { await new Promise(requestAnimationFrame); });
    expect(mocks.zoom).toHaveBeenCalledExactlyOnceWith(null);
    expect(mocks.request).not.toHaveBeenCalled();
    expect(document.activeElement).toBe(first);
  });

  it("keeps a newer shared zoom that overtakes the owner's unzoom acknowledgement", async () => {
    mocks.request.mockResolvedValue({ ...split, zoomed_terminal_id: "b" });
    mocks.zoom.mockImplementation(async () => {
      publishSessionView({ session, attachment_id: "primary-owner", view: { ...split, revision: "9" } });
      publishSessionView({ session, attachment_id: "secondary", view: { ...split, revision: "10", zoomed_terminal_id: "b" } });
    });
    render(<SessionViewSurface {...props()} prefix_settings={{ document: { schema_version: 1, overrides: [] }, bindings: new Map(), platform: "other" }} />);
    await waitFor(() => expect(screen.getAllByLabelText("Terminal input")).toHaveLength(2));
    const [first, second] = screen.getAllByLabelText("Terminal input");
    await waitFor(() => expect(document.activeElement).toBe(second));
    await act(async () => {
      fireEvent.keyDown(second, { key: "b", code: "KeyB", ctrlKey: true });
      fireEvent.keyDown(second, { key: "ArrowLeft", code: "ArrowLeft" });
    });
    expect(document.activeElement).toBe(second);
    expect(first.closest<HTMLElement>(".view-pane")?.style.visibility).toBe("hidden");
    expect(second.closest<HTMLElement>(".view-pane")?.style.width).toBe("640px");
    expect(mocks.unmount).not.toHaveBeenCalled();
  });

});

describe("delayed pane dismissal", () => {
  const survivor: SessionView = {
    ...initial, revision: "2", layout: { kind: "terminal", terminal_id: "b" },
    panes: [{ ...initial.panes[0], terminal_id: "b" }], terminals: [terminal("b")],
  };

  async function endedSplit() {
    const actions = { ...props(), on_dismiss: vi.fn(), on_view: vi.fn() };
    mocks.request.mockResolvedValue(split);
    const mounted = render(<SessionViewSurface {...actions} />);
    await waitFor(() => expect(mocks.connect).toHaveBeenCalledOnce());
    mounted.rerender(<SessionViewSurface {...actions} phase="ended" />);
    mocks.request.mockClear();
    const close = screen.getByRole("button", { name: "Close" });

    async function leave(change: "switch tabs" | "unmount") {
      if (change === "unmount") {
        mounted.unmount();
      } else {
        // Both sessions have a pane named "b". A stale lookup must not detach the new one.
        const other = { ...session, session_id: "other", view_id: "other-view" };
        const other_view = { ...split, session_id: other.session_id, view_id: other.view_id };
        mocks.request.mockResolvedValue(other_view);
        mounted.rerender(<SessionViewSurface {...actions} session={other} />);
        await waitFor(() => expect(actions.on_view).toHaveBeenCalledWith(other, other_view));
        await waitFor(() => expect(mocks.connect).toHaveBeenCalledWith(
          expect.objectContaining({ session_id: other.session_id, terminal_id: "b" }), expect.anything(),
        ));
      }
      // Disposing a mounted secondary legitimately detaches its own attachment.
      mocks.detach.mockClear();
      actions.on_view.mockClear();
    }
    return { actions, close, leave, mounted };
  }

  it.each(["switch tabs", "unmount"] as const)("ignores a late layout after we %s", async (change) => {
    const { actions, close, leave } = await endedSplit();
    let finish!: (view: SessionView) => void;
    mocks.request.mockReturnValueOnce(new Promise<SessionView>((resolve) => { finish = resolve; }));
    fireEvent.click(close);
    expect(mocks.request).toHaveBeenCalledExactlyOnceWith(session.target, { kind: "get", session_id: session.session_id });
    await leave(change);
    await act(async () => { finish(survivor); });
    expect(mocks.detach).not.toHaveBeenCalled();
    expect(actions.on_view).not.toHaveBeenCalled();
    expect(actions.on_select_terminal).not.toHaveBeenCalled();
    expect(actions.on_dismiss).not.toHaveBeenCalled();
  });

  it("ignores a missing-session response after switching tabs", async () => {
    const { actions, close, leave } = await endedSplit();
    let fail!: (failure: unknown) => void;
    mocks.request.mockReturnValueOnce(new Promise<SessionView>((_, reject) => { fail = reject; }));
    fireEvent.click(close);
    await leave("switch tabs");
    await act(async () => { fail({ code: "session_not_found", message: "Session no longer exists" }); });
    expect(actions.on_dismiss).not.toHaveBeenCalled();
    expect(notifications.snapshot().entries).toHaveLength(0);
  });

  it("keeps the other final screen when the session disappears during Close", async () => {
    const { actions, close } = await endedSplit();
    const second = screen.getAllByLabelText("Terminal input")[1];
    mocks.request.mockRejectedValueOnce({ code: "session_not_found" });
    mocks.attachment_state = { ...initialAttachmentState(), phase: "disconnected" };
    fireEvent.click(close);
    await waitFor(() => expect(document.activeElement).toBe(second));
    expect(actions.on_dismiss).not.toHaveBeenCalled();
    expect(mocks.detach).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Close" }));
    expect(actions.on_dismiss).toHaveBeenCalledOnce();
    expect(mocks.request).toHaveBeenCalledOnce();
  });

  it("defers transferring a live sibling until all the exited screens have been dismissed", async () => {
    mocks.request.mockResolvedValueOnce(three).mockResolvedValue(survivor);
    const actions = { ...props(), on_dismiss: vi.fn() };
    const mounted = render(<SessionViewSurface {...actions} />);
    await waitFor(() => expect(screen.getAllByLabelText("Terminal input")).toHaveLength(3));
    const [, second, third] = screen.getAllByLabelText("Terminal input");
    mounted.rerender(<SessionViewSurface {...actions} phase="ended" />);
    fireEvent.click(screen.getByRole("button", { name: "Close" }));
    await waitFor(() => expect(document.activeElement).toBe(second));
    expect(screen.getAllByRole("textbox", { name: "Terminal input" })).toEqual([second, third]);
    expect(actions.on_select_terminal).not.toHaveBeenCalled();
    expect(mocks.detach).not.toHaveBeenCalled();
    // The mock shares a connection state. Only C is absent from the daemon's layout.
    mocks.attachment_state = { ...initialAttachmentState(), phase: "disconnected" };
    act(() => third.focus());
    fireEvent.click(screen.getByRole("button", { name: "Close" }));
    await waitFor(() => expect(actions.on_select_terminal).toHaveBeenCalledExactlyOnceWith(
      expect.objectContaining({ terminal_id: "b" }),
    ));
    expect(actions.on_dismiss).not.toHaveBeenCalled();
  });

  it.each(["switch tabs", "unmount"] as const)("does not select a survivor if we %s during detach", async (change) => {
    const { actions, close, leave } = await endedSplit();
    let finish!: () => void;
    mocks.detach.mockReturnValueOnce(new Promise<void>((resolve) => { finish = resolve; }));
    mocks.request.mockResolvedValueOnce(survivor);
    await act(async () => { fireEvent.click(close); });
    expect(mocks.detach).toHaveBeenCalled();
    expect(actions.on_select_terminal).not.toHaveBeenCalled();
    await leave(change);
    await act(async () => { finish(); });
    expect(actions.on_select_terminal).not.toHaveBeenCalled();
    expect(actions.on_dismiss).not.toHaveBeenCalled();
  });

  it("keeps the final output available for another try when the layout request fails", async () => {
    const { actions, close } = await endedSplit();
    mocks.request.mockRejectedValueOnce(new Error("Connection lost")).mockResolvedValueOnce(survivor);
    await act(async () => { fireEvent.click(close); });
    expect(notifications.snapshot().entries).toMatchObject([{ title: { id: "pane.close_failed" } }]);
    expect(actions.on_select_terminal).not.toHaveBeenCalled();
    expect(screen.getAllByTestId("terminal-surface")).toHaveLength(2);
    expect(screen.getByRole("button", { name: "Close", busy: false })).toBe(close);
    await act(async () => { fireEvent.click(close); });
    expect(actions.on_select_terminal).toHaveBeenCalledOnce();
  });

  it("discards a late reply after leaving and returning to the same mounted tab", async () => {
    const { actions, close, mounted } = await endedSplit();
    let finish!: (view: SessionView) => void;
    mocks.request.mockReturnValueOnce(new Promise<SessionView>((resolve) => { finish = resolve; }));
    fireEvent.click(close);
    mounted.rerender(<SessionViewSurface {...actions} phase="ended" selected_session_key="other" />);
    mounted.rerender(<SessionViewSurface {...actions} phase="ended" />);
    expect(screen.getByRole("button", { name: "Close", busy: false })).toBe(close);
    await act(async () => { finish(survivor); });
    expect(actions.on_select_terminal).not.toHaveBeenCalled();
    expect(mocks.detach).not.toHaveBeenCalled();
  });

  it("ignores an older layout when choosing what to detach", async () => {
    const { actions, close } = await endedSplit();
    mocks.request.mockResolvedValueOnce({ ...survivor, revision: "0" });
    await act(async () => { fireEvent.click(close); });
    expect(mocks.detach).not.toHaveBeenCalled();
    expect(actions.on_select_terminal).not.toHaveBeenCalled();
    expect(screen.getByRole("button", { name: "Close", busy: false })).toBe(close);
  });

  it("requests one layout and transfers the survivor once for repeated Close clicks", async () => {
    const { actions, close } = await endedSplit();
    let finish!: (view: SessionView) => void;
    mocks.request.mockReturnValue(new Promise<SessionView>((resolve) => { finish = resolve; }));
    fireEvent.click(close);
    expect(screen.getByRole("button", { name: "Closing…", busy: true })).toBe(close);
    expect(close.hasAttribute("disabled")).toBe(true);
    fireEvent.click(close);
    await act(async () => { finish(survivor); });
    expect(mocks.request).toHaveBeenCalledOnce();
    expect(actions.on_select_terminal).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({
      session_id: session.session_id, terminal_id: "b",
    }));
    expect(actions.on_dismiss).not.toHaveBeenCalled();
  });
});
