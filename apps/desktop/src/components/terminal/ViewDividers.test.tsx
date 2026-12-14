// @vitest-environment jsdom
import { useEffect, useRef, useState } from "react";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { DividerResize, SessionSummary, SessionView } from "../../lib/types";
import { publishLayoutOwnerChange, publishPaneResizeResult, publishSessionView, registerAttachmentControl, subscribeSessionViews } from "../../features/attachment/componentActions";
import { ViewDividers } from "./ViewDividers";

class TestPointerEvent extends MouseEvent {
  readonly pointerId: number;
  readonly isPrimary: boolean;
  constructor(type: string, options: PointerEventInit = {}) {
    super(type, options);
    this.pointerId = options.pointerId ?? 1;
    this.isPrimary = options.isPrimary ?? true;
  }
}

const size = { columns: 80, rows: 24, pixel_width: null, pixel_height: null };
const session: SessionSummary = { target: { kind: "local" }, session_id: "root", terminal_id: "a", name: "Root", status: "running", next_sequence: "0", terminal_size: size };
const leaf = (terminal_id: string) => ({ kind: "terminal" as const, terminal_id });
const initial: SessionView = {
  session_id: "root", session_name: "Root", view_id: "view", revision: "1", canvas_size: size, zoomed_terminal_id: null,
  layout: { kind: "split", axis: "horizontal", children: [leaf("a"), leaf("b")] },
  panes: [{ terminal_id: "a", left: 0, top: 0, columns: 40, rows: 24 }, { terminal_id: "b", left: 41, top: 0, columns: 39, rows: 24 }],
  terminals: ["a", "b"].map((terminal_id) => ({ terminal_id, name: terminal_id, terminal_size: size, next_sequence: "0" })),
};
const resized = (position = 45, revision = "2"): SessionView => ({ ...initial, revision,
  layout: { kind: "split", axis: "horizontal", children: [leaf("a"), leaf("b")], weights: [position, 79 - position] },
  panes: [{ ...initial.panes[0], columns: position }, { ...initial.panes[1], left: position + 1, columns: 79 - position }],
});
const resize = vi.fn(async (_divider: DividerResize, _request_id: string) => {});
const confirm = vi.fn();
const resume = vi.fn();
const errors = vi.fn();
const stops: (() => void)[] = [];
let owned = true;
let held_elsewhere = false;
const request_control = vi.fn(async () => {});
let captured: WeakMap<HTMLElement, number>;
let frames: Map<number, FrameRequestCallback>;
let next_frame: number;
let viewport_holds: number;

function Fixture({ view = initial, cell = { width: 8, height: 16 }, enabled = true, current_session = session, current_view }: {
  view?: SessionView; cell?: { width: number; height: number }; enabled?: boolean; current_session?: SessionSummary;
  current_view?(): SessionView | null;
}) {
  const [current, setCurrent] = useState(view);
  const [busy, setBusy] = useState(false);
  const busy_ref = useRef(false);
  useEffect(() => { setCurrent(view); }, [view]);
  useEffect(() => subscribeSessionViews((event) => {
    if (event.view?.session_id === current_session.session_id) setCurrent((previous) =>
      previous.view_id !== event.view!.view_id || BigInt(event.view!.revision) >= BigInt(previous.revision) ? event.view! : previous);
  }), [current_session]);
  return <div>
    <output data-testid="busy">{String(busy)}</output>
    <output data-testid="geometry">{current.panes[0].columns}</output>
    <ViewDividers session={current_session} view={current} current_view={current_view} cell={cell} enabled={enabled} can_begin={() => !busy_ref.current}
      on_busy={(next) => { busy_ref.current = next; setBusy(next); }} on_error={errors} on_resume={resume}
      on_confirm={(next) => { confirm(next); setCurrent(next); }} />
  </div>;
}

function down(handle = screen.getByRole("separator"), x = 324, y = 100) {
  fireEvent.pointerDown(handle, { pointerId: 1, button: 0, clientX: x, clientY: y });
  return handle;
}
function paint() {
  const ready = [...frames];
  frames.clear();
  act(() => { for (const [, callback] of ready) callback(0); });
}
function move(handle: HTMLElement, x: number, y = 100, paint_now = true) {
  fireEvent.pointerMove(handle, { pointerId: 1, clientX: x, clientY: y });
  if (paint_now) paint();
}
async function acknowledge(view: SessionView, index = resize.mock.calls.length - 1) {
  await act(async () => publishPaneResizeResult({ session, attachment_id: "owner", request_id: resize.mock.calls[index][1], view, error: null }));
}

beforeEach(() => {
  owned = true;
  held_elsewhere = false;
  captured = new WeakMap();
  frames = new Map();
  next_frame = 0;
  viewport_holds = 0;
  vi.stubGlobal("requestAnimationFrame", (callback: FrameRequestCallback) => {
    const id = ++next_frame;
    frames.set(id, callback);
    return id;
  });
  vi.stubGlobal("cancelAnimationFrame", (id: number) => frames.delete(id));
  vi.stubGlobal("PointerEvent", TestPointerEvent);
  Object.defineProperty(HTMLElement.prototype, "setPointerCapture", { configurable: true, value(this: HTMLElement, pointer_id: number) { captured.set(this, pointer_id); } });
  Object.defineProperty(HTMLElement.prototype, "hasPointerCapture", { configurable: true, value(this: HTMLElement, pointer_id: number) { return captured.get(this) === pointer_id; } });
  Object.defineProperty(HTMLElement.prototype, "releasePointerCapture", { configurable: true, value(this: HTMLElement) { captured.delete(this); } });
  stops.push(registerAttachmentControl({ attachmentId: () => "owner", session: () => session, connection: () => ({ phase: "attached", error_code: null }), layoutOwned: () => owned,
    layoutLease: () => ({ held: owned || held_elsewhere, owned_by_client: owned }), requestResizeControl: request_control,
    resizeWithWindow: () => false, toggleResizeWithWindow: async () => {},
    suspendViewportResize: () => { viewport_holds++; return () => { viewport_holds--; }; },
    enqueueViewportResize: () => {}, proposeViewportSize: () => null,
    resizeDivider: resize, resizePane: async () => {}, setViewZoom: async () => {}, reconnect: async () => null, reset: () => {} }));
});
afterEach(() => {
  cleanup(); for (const stop of stops.splice(0)) stop();
  expect(viewport_holds).toBe(0);
  for (const method of ["setPointerCapture", "hasPointerCapture", "releasePointerCapture"]) Reflect.deleteProperty(HTMLElement.prototype, method);
  vi.restoreAllMocks(); vi.unstubAllGlobals(); vi.clearAllMocks();
});

describe("equalizing adjacent panes", () => {
  it("sends one resize on double-click and waits for confirmed geometry", async () => {
    render(<Fixture view={resized(45)} />);
    const handle = screen.getByRole("separator");
    expect(handle.getAttribute("aria-valuetext")).toBe("45 and 34 columns");
    expect(handle.getAttribute("aria-keyshortcuts")).toBe("Enter");
    expect(handle.getAttribute("aria-description")).toContain("Enter to balance");
    expect(screen.getByText(/Double-click/)).toBeTruthy();
    for (const detail of [1, 2]) {
      down(handle, 364);
      fireEvent.pointerUp(handle, { pointerId: 1, clientX: 364, clientY: 100 });
      fireEvent.click(handle, { detail });
    }
    expect(resize).not.toHaveBeenCalled();
    fireEvent.doubleClick(handle, { button: 0 });
    expect(resize).toHaveBeenCalledExactlyOnceWith({
      view_id: "view", expected_revision: "2", split_path: [], boundary: 0, position: 40,
    }, expect.any(String));
    expect(screen.getByTestId("geometry").textContent).toBe("45");
    expect(screen.getByTestId("busy").textContent).toBe("true");
    fireEvent.keyDown(handle, { key: "Enter" });
    fireEvent.doubleClick(handle);
    await acknowledge(resized(40, "3"));
    expect(handle.getAttribute("aria-valuetext")).toBe("40 and 39 columns");
    expect(handle.hasAttribute("aria-keyshortcuts")).toBe(false);
    expect(resize).toHaveBeenCalledTimes(1);
    expect(screen.getByTestId("geometry").textContent).toBe("40");
    expect(screen.getByTestId("busy").textContent).toBe("false");
  });

  it("uses plain Enter to equalize only the panes below the first separator", async () => {
    const vertical = (middle: number, revision: string): SessionView => ({ ...initial, revision,
      layout: { kind: "split", axis: "vertical", children: [leaf("a"), leaf("b"), leaf("c")] },
      panes: [
        { terminal_id: "a", left: 0, top: 0, columns: 80, rows: 5 },
        { terminal_id: "b", left: 0, top: 6, columns: 80, rows: middle },
        { terminal_id: "c", left: 0, top: 7 + middle, columns: 80, rows: 17 - middle },
      ],
      terminals: [...initial.terminals, { ...initial.terminals[0], terminal_id: "c", name: "c" }],
    });
    render(<Fixture view={vertical(4, "1")} />);
    const handle = screen.getAllByRole("separator")[1];
    expect(handle.getAttribute("aria-valuetext")).toBe("4 and 13 rows");
    expect(handle.getAttribute("aria-description")).toContain("Up or Down · Alt for 5 rows");
    for (const modifier of ["shiftKey", "altKey", "ctrlKey", "metaKey"]) {
      fireEvent.keyDown(handle, { key: "Enter", [modifier]: true });
    }
    expect(resize).not.toHaveBeenCalled();
    fireEvent.keyDown(handle, { key: "Enter" });
    expect(resize).toHaveBeenCalledExactlyOnceWith({
      view_id: "view", expected_revision: "1", split_path: [], boundary: 1, position: 15,
    }, expect.any(String));
    await acknowledge(vertical(9, "2"));
    expect(confirm).toHaveBeenCalledExactlyOnceWith(vertical(9, "2"));
  });

  it.each([39, 40])("keeps an already balanced divider at column %i", (position) => {
    render(<Fixture view={resized(position)} />);
    const handle = screen.getByRole("separator");
    fireEvent.doubleClick(handle);
    fireEvent.keyDown(handle, { key: "Enter" });
    expect(resize).not.toHaveBeenCalled();
    expect(screen.getByTestId("busy").textContent).toBe("false");
    expect(viewport_holds).toBe(0);
  });

  it("does not queue equalization behind an outstanding keyboard resize", async () => {
    render(<Fixture view={resized(45)} />);
    const handle = screen.getByRole("separator");
    fireEvent.keyDown(handle, { key: "ArrowRight" });
    fireEvent.keyDown(handle, { key: "Enter" });
    fireEvent.doubleClick(handle);
    await acknowledge(resized(46, "3"));
    expect(resize).toHaveBeenCalledTimes(1);
    expect(screen.getByTestId("busy").textContent).toBe("false");
  });

  it.each(["unowned", "disabled", "stale"])("ignores gestures when the divider is %s", (reason) => {
    owned = reason !== "unowned";
    const view = resized(45);
    render(<Fixture view={view} enabled={reason !== "disabled"} current_view={() => reason === "stale" ? resized(50, "3") : view} />);
    const handle = screen.getByRole("separator");
    fireEvent.doubleClick(handle);
    fireEvent.keyDown(handle, { key: "Enter" });
    expect(resize).not.toHaveBeenCalled();
    expect(screen.getByTestId("busy").textContent).toBe("false");
  });
});

describe("GUI divider dragging", () => {
  it.each(["horizontal", "vertical"] as const)("keeps capture and its original cell scale across %s resize refreshes", async (axis) => {
    const base = { width: 7.825, height: 16.625 };
    const vertical: SessionView = { ...initial,
      layout: { kind: "split", axis: "vertical", children: [leaf("a"), leaf("b")] },
      panes: [{ ...initial.panes[0], columns: 80, rows: 12 }, { ...initial.panes[1], left: 0, top: 13, columns: 80, rows: 11 }],
    };
    const original = axis === "horizontal" ? initial : vertical;
    const position = axis === "horizontal" ? 40 : 12;
    const unit = axis === "horizontal" ? base.width : base.height;
    const anchor = (position + 0.5) * unit;
    const point = (amount: number) => axis === "horizontal"
      ? { x: anchor + amount * unit, y: 100 }
      : { x: 100, y: anchor + amount * unit };
    const nextView = (amount: number, revision: string): SessionView => axis === "horizontal" ? resized(position + amount, revision) : {
      ...vertical, revision, layout: { ...vertical.layout, ...{ weights: [position + amount, 23 - position - amount] } },
      panes: [{ ...vertical.panes[0], rows: position + amount }, { ...vertical.panes[1], top: position + amount + 1, rows: 23 - position - amount }],
    };
    const mounted = render(<Fixture view={original} cell={base} />);
    const start = point(0);
    const handle = down(undefined, start.x, start.y);
    const first = point(1);
    move(handle, first.x, first.y);
    await acknowledge(nextView(1, "2"));
    // The same font produces different per-cell averages after xterm rounds
    // the resized screen to whole pixels. A DOM refresh is still this drag.
    mounted.rerender(<Fixture view={nextView(1, "2")} cell={{ width: 352 / 45, height: 199 / 12 }} />);
    expect(captured.get(handle)).toBe(1);
    expect(viewport_holds).toBe(1);
    expect(screen.getByTestId("busy").textContent).toBe("true");
    expect(screen.getByRole("separator")).toBe(handle);
    const second = point(4);
    move(handle, second.x, second.y);
    expect(resize).toHaveBeenCalledTimes(2);
    expect(resize.mock.calls[1][0]).toMatchObject({ position: position + 4, expected_revision: "2" });
    await acknowledge(nextView(4, "3"));
    expect(captured.get(handle)).toBe(1);
    fireEvent.pointerUp(handle, { pointerId: 1, clientX: second.x, clientY: second.y });
    expect(captured.has(handle)).toBe(false);
    expect(viewport_holds).toBe(0);
    expect(screen.getByTestId("busy").textContent).toBe("false");
    expect(resize).toHaveBeenCalledTimes(2);
  });

  it("coalesces pointer moves and preview updates into one target per paint", async () => {
    render(<Fixture />);
    const handle = down();
    move(handle, 332, 100, false);
    move(handle, 340, 100, false);
    move(handle, 348, 100, false);
    expect(resize).not.toHaveBeenCalled();
    expect(document.querySelector(".view-divider-preview")).toBeNull();
    expect(frames.size).toBe(1);
    paint();
    expect(resize).toHaveBeenCalledTimes(1);
    expect(resize.mock.calls[0][0]).toMatchObject({ position: 43 });
    expect(document.querySelector<HTMLElement>(".view-divider-preview")!.style.left).toBe("348px");
    move(handle, 356, 100, false);
    move(handle, 364, 100, false);
    paint();
    expect(resize).toHaveBeenCalledTimes(1);
    await acknowledge(resized(43));
    expect(resize).toHaveBeenCalledTimes(2);
    expect(resize.mock.calls[1][0]).toMatchObject({ position: 45, expected_revision: "2" });
    await acknowledge(resized(45, "3"));
    fireEvent.pointerUp(handle, { pointerId: 1, clientX: 364, clientY: 100 });
    expect(screen.getByTestId("busy").textContent).toBe("false");
  });

  it("anchors a held pointer to its starting scale and uses refreshed measurements for the next gesture", async () => {
    const mounted = render(<Fixture />);
    const handle = down();
    mounted.rerender(<Fixture cell={{ width: 16, height: 32 }} />);
    move(handle, 340);
    expect(resize.mock.calls[0][0]).toMatchObject({ position: 42, expected_revision: "1" });
    await acknowledge(resized(42));
    fireEvent.pointerUp(handle, { pointerId: 1, clientX: 340, clientY: 100 });
    expect(screen.getByTestId("busy").textContent).toBe("false");
    down(handle, 680);
    move(handle, 696);
    expect(resize.mock.calls[1][0]).toMatchObject({ position: 43, expected_revision: "2" });
    await acknowledge(resized(43, "3"));
    fireEvent.pointerUp(handle, { pointerId: 1, clientX: 696, clientY: 100 });
    expect(screen.getByTestId("busy").textContent).toBe("false");
  });

  it("waits for the next paint when an acknowledgement arrives before queued pointer motion", async () => {
    render(<Fixture />);
    const handle = down();
    move(handle, 332);
    move(handle, 348, 100, false);
    await acknowledge(resized(41));
    expect(resize).toHaveBeenCalledTimes(1);
    expect(frames.size).toBe(1);
    paint();
    expect(resize).toHaveBeenCalledTimes(2);
    expect(resize.mock.calls[1][0]).toMatchObject({ position: 43, expected_revision: "2" });
    await acknowledge(resized(43, "3"));
    fireEvent.pointerUp(handle, { pointerId: 1, clientX: 348, clientY: 100 });
    expect(screen.getByTestId("busy").textContent).toBe("false");
  });

  it("flushes mouseup before the next paint without losing its final target", async () => {
    render(<Fixture />);
    const handle = down();
    move(handle, 332, 100, false);
    fireEvent.pointerUp(handle, { pointerId: 1, clientX: 348, clientY: 100 });
    fireEvent.lostPointerCapture(handle, { pointerId: 1 });
    expect(frames.size).toBe(0);
    expect(captured.has(handle)).toBe(false);
    expect(resize).toHaveBeenCalledTimes(1);
    expect(resize.mock.calls[0][0]).toMatchObject({ position: 43 });
    expect(screen.getByTestId("busy").textContent).toBe("true");
    await acknowledge(resized(43));
    expect(screen.getByTestId("busy").textContent).toBe("false");
    paint();
    expect(resize).toHaveBeenCalledTimes(1);
  });

  it.each(["escape", "unmount", "lease"])("discards an unsent frame on %s and fences cancelled callbacks", async (reason) => {
    const mounted = render(<Fixture />);
    const handle = down();
    move(handle, 332, 100, false);
    const callback = [...frames.values()][0];
    if (reason === "escape") fireEvent.keyDown(window, { key: "Escape" });
    if (reason === "unmount") mounted.unmount();
    if (reason === "lease") { owned = false; await act(async () => publishLayoutOwnerChange()); }
    expect(frames.size).toBe(0);
    act(() => callback(0));
    expect(resize).not.toHaveBeenCalled();
    expect(confirm).not.toHaveBeenCalled();
    if (reason !== "unmount") expect(screen.getByTestId("busy").textContent).toBe("false");
  });

  it.each([4.75, 6, 8, 12])("keeps the divider hit area inside the gap at %s px per cell", (width) => {
    render(<Fixture cell={{ width, height: 14 }} />);
    const { style } = screen.getByRole("separator");
    expect(parseFloat(style.left)).toBeGreaterThanOrEqual(40 * width);
    expect(parseFloat(style.left) + parseFloat(style.width)).toBeLessThanOrEqual(41 * width);
    expect(parseFloat(style.width)).toBe(Math.min(width, 8));
  });

  it("captures the pointer, snaps without a grab jump, and renders only confirmed geometry", async () => {
    render(<Fixture />);
    const handle = down(undefined, 321);
    expect(handle.style.width).toBe("8px");
    expect(captured.get(handle)).toBe(1);
    move(handle, 324);
    expect(resize).not.toHaveBeenCalled();
    move(handle, 362);
    expect(resize).toHaveBeenCalledExactlyOnceWith({ view_id: "view", expected_revision: "1", split_path: [], boundary: 0, position: 45 }, expect.any(String));
    expect(screen.getByTestId("geometry").textContent).toBe("40");
    await acknowledge(resized(45));
    expect(screen.getByTestId("geometry").textContent).toBe("45");
    fireEvent.pointerUp(handle, { pointerId: 1, clientX: 362, clientY: 100 });
    expect(captured.has(handle)).toBe(false);
    expect(screen.getByTestId("busy").textContent).toBe("false");
  });

  it("targets an outer divider exactly when a child split has the same axis", async () => {
    const nested: SessionView = { ...initial, layout: { kind: "split", axis: "horizontal", children: [
      { kind: "split", axis: "horizontal", children: [leaf("a"), leaf("b")] }, leaf("c"),
    ] }, panes: [{ ...initial.panes[0], columns: 19 }, { ...initial.panes[1], left: 20, columns: 20 },
      { ...initial.panes[1], terminal_id: "c", left: 41, columns: 39 }] };
    render(<Fixture view={nested} />);
    const outer = document.querySelector<HTMLElement>('[data-divider-path="root.0"]')!;
    down(outer);
    move(outer, 332);
    expect(resize.mock.calls[0][0]).toEqual({ view_id: "view", expected_revision: "1", split_path: [], boundary: 0, position: 41 });
    await acknowledge({ ...nested, revision: "2" });
    fireEvent.pointerCancel(outer, { pointerId: 1 });
    const inner = document.querySelector<HTMLElement>('[data-divider-path="root.0.0"]')!;
    down(inner, 156);
    move(inner, 164);
    expect(resize.mock.calls[1][0]).toMatchObject({ split_path: [0], boundary: 0, position: 20, expected_revision: "2" });
    await acknowledge({ ...nested, revision: "3" });
  });

  it("coalesces pending targets, accepts own weight broadcasts, and keeps the final mouseup target after capture release", async () => {
    render(<Fixture />);
    const handle = down();
    move(handle, 332);
    move(handle, 340);
    move(handle, 348);
    fireEvent.pointerUp(handle, { pointerId: 1, clientX: 356, clientY: 100 });
    fireEvent.lostPointerCapture(handle, { pointerId: 1 });
    expect(resize).toHaveBeenCalledTimes(1);
    await act(async () => publishSessionView({ session, attachment_id: "observer", view: resized(41) }));
    expect(screen.getByTestId("busy").textContent).toBe("true");
    await acknowledge(resized(41));
    expect(resize).toHaveBeenCalledTimes(2);
    expect(resize.mock.calls[1][0]).toMatchObject({ expected_revision: "2", position: 44 });
    await acknowledge(resized(44, "3"));
    expect(screen.getByTestId("busy").textContent).toBe("false");
    expect(screen.getByTestId("geometry").textContent).toBe("44");
  });

  it("drops pending work when another mutation overtakes the exact result", async () => {
    render(<Fixture />);
    const handle = down();
    move(handle, 332);
    move(handle, 340);
    await act(async () => publishSessionView({ session, attachment_id: "observer", view: resized(60, "9") }));
    await acknowledge(resized(41));
    expect(resize).toHaveBeenCalledTimes(1);
    expect(confirm).not.toHaveBeenCalled();
    expect(screen.getByTestId("geometry").textContent).toBe("60");
    expect(screen.getByTestId("busy").textContent).toBe("false");
  });

  it("uses backend minimum geometry instead of the pointer preview", async () => {
    render(<Fixture />);
    const handle = down();
    move(handle, -1000);
    expect(resize.mock.calls[0][0].position).toBe(0);
    await acknowledge(resized(3));
    expect(screen.getByTestId("geometry").textContent).toBe("3");
    fireEvent.pointerUp(handle, { pointerId: 1, clientX: -1000, clientY: 100 });
    expect(resize).toHaveBeenCalledTimes(1);
  });

  it.each(["escape", "cancel", "capture", "blur"])("cancels %s before an ACK, preserves published geometry and prevents a second in-flight gesture", async (reason) => {
    render(<Fixture />);
    const handle = down();
    move(handle, 332);
    move(handle, 340);
    if (reason === "escape") fireEvent.keyDown(window, { key: "Escape" });
    if (reason === "cancel") fireEvent.pointerCancel(handle, { pointerId: 1 });
    if (reason === "capture") fireEvent.lostPointerCapture(handle, { pointerId: 1 });
    if (reason === "blur") fireEvent.blur(window);
    expect(screen.getByTestId("busy").textContent).toBe("true");
    down(handle); move(handle, 348);
    expect(resize).toHaveBeenCalledTimes(1);
    await acknowledge(resized(41));
    expect(confirm).not.toHaveBeenCalled();
    expect(screen.getByTestId("geometry").textContent).toBe("41");
    down(handle); move(handle, 332);
    expect(resize).toHaveBeenCalledTimes(2);
    expect(resize.mock.calls[1][0].expected_revision).toBe("2");
    await acknowledge(resized(42, "3"));
  });

  it.each(["view", "topology", "canvas", "zoom", "disabled", "session", "lease"])("cancels a gesture on %s changes without applying stale callbacks", async (change) => {
    const mounted = render(<Fixture />);
    const handle = down(); move(handle, 332); move(handle, 340);
    if (change === "lease") { owned = false; await act(async () => publishLayoutOwnerChange()); }
    else mounted.rerender(<Fixture
      current_session={change === "session" ? { ...session, session_id: "other" } : session}
      enabled={change !== "disabled"}
      view={change === "view" ? { ...initial, view_id: "replacement" }
        : change === "topology" ? { ...initial, layout: { kind: "split", axis: "vertical", children: [leaf("a"), leaf("b")] } }
        : change === "canvas" ? { ...initial, canvas_size: { ...size, columns: 100 } }
        : change === "zoom" ? { ...initial, zoomed_terminal_id: "a" } : initial} />);
    expect(screen.getByTestId("busy").textContent).toBe("true");
    await acknowledge(resized(41));
    expect(confirm).not.toHaveBeenCalled();
    expect(resize).toHaveBeenCalledTimes(1);
  });

  it("explains inactive dividers without taking control or reporting a failure on click", async () => {
    owned = false;
    render(<Fixture view={resized(45)} />);
    const handle = screen.getByRole("separator");
    expect(handle.getAttribute("aria-disabled")).toBe("true");
    expect(handle.tabIndex).toBe(-1);
    expect(handle.getAttribute("aria-description")).toContain("Take resize control");
    expect(screen.getByText("Layout → Take resize control")).toBeTruthy();
    expect(handle.hasAttribute("aria-keyshortcuts")).toBe(false);
    expect(fireEvent.pointerDown(handle, { button: 0, pointerId: 1 })).toBe(false);
    move(handle, 380);
    fireEvent.doubleClick(handle);
    held_elsewhere = true;
    act(() => publishLayoutOwnerChange());
    expect(handle.getAttribute("aria-description")).toContain("current owner must release");
    expect(screen.queryByText(/Layout →/)).toBeNull();
    down(handle);
    expect(request_control).not.toHaveBeenCalled();
    expect(errors).not.toHaveBeenCalled();
    expect(resize).not.toHaveBeenCalled();
    owned = true; await act(async () => publishLayoutOwnerChange());
    expect(handle.getAttribute("aria-description")).toContain("Enter to balance");
    expect(handle.getAttribute("aria-keyshortcuts")).toBe("Enter");
    expect(handle.tabIndex).toBe(0);
    expect(screen.queryByText(/current owner must release/)).toBeNull();
  });

  it("reports server capability errors for the current owner", async () => {
    render(<Fixture />);
    resize.mockRejectedValueOnce(new Error("This server does not support pane resizing."));
    move(down(), 332);
    await waitFor(() => expect(errors).toHaveBeenLastCalledWith("This server does not support pane resizing."));
    expect(screen.getByTestId("busy").textContent).toBe("false");
  });

  it("offers the relevant keys and resumes the terminal on plain Escape", () => {
    render(<Fixture />);
    const handle = screen.getByRole("separator");
    handle.focus();
    expect(handle.getAttribute("aria-description")).toBe("Left or Right · Alt for 5 columns · Esc to resume");
    fireEvent.keyDown(handle, { key: "Escape", shiftKey: true });
    fireEvent.keyDown(handle, { key: "Escape", repeat: true });
    expect(resume).not.toHaveBeenCalled();
    fireEvent.keyDown(handle, { key: "Escape" });
    expect(resume).toHaveBeenCalledOnce();
    expect(resize).not.toHaveBeenCalled();
  });

  it("returns to the terminal before a keyboard resize reply and still applies it once", async () => {
    render(<Fixture />);
    const handle = screen.getByRole("separator");
    handle.focus();
    fireEvent.keyDown(handle, { key: "ArrowRight" });
    expect(resize).toHaveBeenCalledOnce();
    fireEvent.keyDown(handle, { key: "Escape" });
    expect(resume).toHaveBeenCalledOnce();
    expect(screen.getByTestId("busy").textContent).toBe("true");
    await acknowledge(resized(41));
    expect(confirm).toHaveBeenCalledExactlyOnceWith(resized(41));
    expect(resume).toHaveBeenCalledOnce();
    expect(screen.getByTestId("busy").textContent).toBe("false");
  });

  it("supports keyboard adjustment of a focused separator and confirms minimum no-ops", async () => {
    render(<Fixture />);
    const handle = screen.getByRole("separator");
    fireEvent.keyDown(handle, { key: "ArrowRight", altKey: true });
    expect(resize.mock.calls[0][0].position).toBe(45);
    await acknowledge(initial);
    expect(screen.getByTestId("busy").textContent).toBe("false");
    fireEvent.keyDown(handle, { key: "ArrowDown" });
    expect(resize).toHaveBeenCalledTimes(1);
  });
});
