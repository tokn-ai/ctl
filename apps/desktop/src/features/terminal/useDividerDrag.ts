import { useEffect, useRef, useState } from "react";
import type { KeyboardEvent, MouseEvent, PointerEvent } from "react";
import type { SessionSummary, SessionView } from "../../lib/types";
import type { DisplayText } from "../i18n/messages";
import { localizedErrorText } from "../../lib/errors";
import { resizeSessionDivider, sessionLayoutOwned, suspendSessionViewportResize } from "../attachment/componentActions";
import { useResizeControl } from "../attachment/useResizeControl";
import { dividerKeyStep } from "../commands/dividerKeys";
import { sessionKey } from "../targets/targets";
import { balancedDividerPosition, dividerPosition, layoutTopology, type ViewDivider } from "./viewLayout";

export interface DividerDragOptions {
  session: SessionSummary | null;
  view: SessionView | null;
  cell: { width: number; height: number };
  enabled: boolean;
  current_view?(): SessionView | null;
  can_begin(): boolean;
  on_busy(busy: boolean): void;
  on_error(message: DisplayText | null): void;
  on_confirm(view: SessionView): void;
  on_resume(): void;
}

interface Drag {
  divider: ViewDivider;
  baseline: SessionView;
  session: SessionSummary;
  signature: string;
  element: HTMLElement;
  pointer_id: number | null;
  coordinate: number;
  initial_position: number;
  latest_position: number;
  pending: number | null;
  running: boolean;
  frame: number | null;
  cell: { width: number; height: number };
  resume_viewport(): void;
}

function currentView(options: DividerDragOptions): SessionView | null {
  return options.current_view ? options.current_view() : options.view;
}

function signature(options: DividerDragOptions): string {
  const { session, enabled } = options;
  const view = currentView(options);
  return JSON.stringify([session && sessionKey(session), view?.view_id, view && layoutTopology(view.layout),
    view?.canvas_size.columns, view?.canvas_size.rows, view?.zoomed_terminal_id, enabled]);
}

/** Capture one divider interaction and send only the latest unsent grid target. */
export function useDividerDrag(options: DividerDragOptions) {
  const latest = useRef(options);
  latest.current = options;
  const drag = useRef<Drag | null>(null);
  // Cancellation hides feedback immediately, but the wire operation still
  // needs its exact acknowledgement before another gesture can use its view.
  const in_flight = useRef<Drag | null>(null);
  const [preview, setPreview] = useState<{ path: string; position: number } | null>(null);
  const resize_control = useResizeControl(options.session, null);
  const identity = signature(options);

  function release(worker: Drag) {
    const pointer_id = worker.pointer_id;
    worker.pointer_id = null;
    if (pointer_id !== null && worker.element.hasPointerCapture?.(pointer_id)) {
      worker.element.releasePointerCapture(pointer_id);
    }
  }

  function cancelFrame(worker: Drag) {
    if (worker.frame !== null) cancelAnimationFrame(worker.frame);
    worker.frame = null;
  }

  function finish(worker: Drag) {
    if (drag.current !== worker) return;
    drag.current = null;
    cancelFrame(worker);
    worker.pending = null;
    release(worker);
    worker.resume_viewport();
    setPreview(null);
    if (in_flight.current !== worker) latest.current.on_busy(false);
  }

  function cancel() {
    const worker = drag.current;
    if (worker) finish(worker);
  }
  const cancel_ref = useRef(cancel);
  cancel_ref.current = cancel;

  useEffect(() => {
    if (drag.current && (drag.current.signature !== identity || resize_control !== "owned")) cancel_ref.current();
  }, [identity, resize_control]);
  useEffect(() => {
    const blur = () => cancel_ref.current();
    const escape = (event: globalThis.KeyboardEvent) => {
      // Only an active pointer drag captures Escape globally. While a resize
      // reply is pending the focused control still owns its Escape key.
      if (event.key !== "Escape" || drag.current?.pointer_id == null) return;
      event.preventDefault();
      event.stopPropagation();
      cancel_ref.current();
    };
    window.addEventListener("blur", blur);
    window.addEventListener("keydown", escape, true);
    return () => {
      window.removeEventListener("blur", blur);
      window.removeEventListener("keydown", escape, true);
      cancel_ref.current();
    };
  }, []);

  async function drain(worker: Drag) {
    if (worker.running) return;
    worker.running = true;
    in_flight.current = worker;
    try {
      while (drag.current === worker && worker.pending !== null && worker.frame === null) {
        const position = worker.pending;
        worker.pending = null;
        const next = await resizeSessionDivider(worker.session, {
          view_id: worker.baseline.view_id, expected_revision: worker.baseline.revision,
          split_path: worker.divider.split_path, boundary: worker.divider.boundary, position,
        });
        if (drag.current !== worker) return;
        const current = currentView(latest.current);
        if (signature(latest.current) !== worker.signature || !sessionLayoutOwned(worker.session) ||
          next.view_id !== worker.baseline.view_id || current?.view_id === next.view_id && BigInt(current.revision) > BigInt(next.revision)) {
          finish(worker);
          return;
        }
        worker.baseline = next;
        latest.current.on_confirm(next);
      }
    } catch (failure) {
      if (drag.current === worker) {
        latest.current.on_error(localizedErrorText(failure));
        finish(worker);
      }
    } finally {
      worker.running = false;
      const owns_flight = in_flight.current === worker;
      if (owns_flight) in_flight.current = null;
      if (drag.current === worker && worker.pointer_id === null && worker.pending === null && worker.frame === null) finish(worker);
      else if (owns_flight && !drag.current) latest.current.on_busy(false);
    }
  }

  function begin(divider: ViewDivider, element: HTMLElement): Drag | null {
    const { session, enabled, can_begin } = latest.current;
    const view = currentView(latest.current);
    if (!session || !view || !enabled || drag.current || in_flight.current || !can_begin()) return null;
    // The handle's axis, path and anchor come from the rendered snapshot. A
    // newer synchronous view can guard ACKs, but cannot reinterpret this handle.
    const rendered = latest.current.view;
    if (rendered?.view_id !== view.view_id || rendered.revision !== view.revision) return null;
    if (!sessionLayoutOwned(session)) return null;
    const position = dividerPosition(divider);
    const worker: Drag = {
      divider, baseline: view, session, signature: signature(latest.current), element,
      pointer_id: null, coordinate: 0, initial_position: position, latest_position: position, pending: null, running: false, frame: null,
      cell: { ...latest.current.cell },
      resume_viewport: suspendSessionViewportResize(session),
    };
    drag.current = worker;
    latest.current.on_error(null);
    latest.current.on_busy(true);
    return worker;
  }

  function flush(worker: Drag) {
    cancelFrame(worker);
    if (drag.current !== worker || worker.pending === null) return;
    setPreview({ path: worker.divider.path, position: worker.pending });
    void drain(worker);
  }

  function schedule(worker: Drag, position: number, by_frame = false) {
    if (drag.current !== worker || !sessionLayoutOwned(worker.session)) { finish(worker); return; }
    const extent = worker.divider.vertical ? worker.baseline.canvas_size.columns : worker.baseline.canvas_size.rows;
    const target = Math.max(0, Math.min(extent - 1, position));
    if (target === worker.latest_position) return;
    worker.latest_position = target;
    worker.pending = target;
    if (!by_frame) { flush(worker); return; }
    if (worker.frame !== null) return;
    // Pointer devices can emit many moves between paints. Preview and send
    // only the latest target for that frame, still serializing exact ACKs.
    const frame = requestAnimationFrame(() => {
      if (worker.frame !== frame) return;
      flush(worker);
    });
    worker.frame = frame;
  }

  function move(event: PointerEvent<HTMLElement>, worker: Drag) {
    // xterm rounds each resized screen to pixels, so its measured cell average
    // can change on our own checkpoint. Keep the pointer's original grid scale.
    const cell = worker.cell;
    const coordinate = worker.divider.vertical ? event.clientX : event.clientY;
    const size = worker.divider.vertical ? cell.width : cell.height;
    schedule(worker, worker.initial_position + Math.round((coordinate - worker.coordinate) / size), true);
  }

  function balance(divider: ViewDivider, element: HTMLElement) {
    const position = balancedDividerPosition(divider);
    if (position === null || !sessionLayoutOwned(latest.current.session)) return;
    const worker = begin(divider, element);
    if (!worker) return;
    schedule(worker, position);
    if (!worker.running && worker.pending === null) finish(worker);
  }

  function handlers(divider: ViewDivider) {
    return {
      onDoubleClick: (event: MouseEvent<HTMLElement>) => {
        if (event.button !== 0) return;
        event.preventDefault();
        event.stopPropagation();
        balance(divider, event.currentTarget);
      },
      onPointerDown: (event: PointerEvent<HTMLElement>) => {
        if (event.button !== 0 || event.isPrimary === false) return;
        // An inactive divider must not pull focus away from the shell.
        event.preventDefault();
        event.stopPropagation();
        const worker = begin(divider, event.currentTarget);
        if (!worker) return;
        worker.pointer_id = event.pointerId;
        worker.coordinate = divider.vertical ? event.clientX : event.clientY;
        try { event.currentTarget.setPointerCapture(event.pointerId); }
        catch { finish(worker); }
      },
      onPointerMove: (event: PointerEvent<HTMLElement>) => {
        const worker = drag.current;
        if (!worker || worker.pointer_id !== event.pointerId) return;
        event.preventDefault();
        move(event, worker);
      },
      onPointerUp: (event: PointerEvent<HTMLElement>) => {
        const worker = drag.current;
        if (!worker || worker.pointer_id !== event.pointerId) return;
        event.preventDefault();
        move(event, worker);
        release(worker);
        // Releasing before the next paint must still deliver the final cell.
        flush(worker);
        if (!worker.running && worker.pending === null) finish(worker);
      },
      onPointerCancel: (event: PointerEvent<HTMLElement>) => {
        if (drag.current?.pointer_id === event.pointerId) cancel();
      },
      onLostPointerCapture: (event: PointerEvent<HTMLElement>) => {
        if (drag.current?.pointer_id === event.pointerId) cancel();
      },
      onKeyDown: (event: KeyboardEvent<HTMLElement>) => {
        if (event.nativeEvent.isComposing || event.defaultPrevented) return;
        if ((event.key === "Enter" || event.key === "Escape") && !event.ctrlKey && !event.altKey && !event.shiftKey && !event.metaKey) {
          event.preventDefault();
          event.stopPropagation();
          if (event.repeat) return;
          if (event.key === "Escape") latest.current.on_resume();
          else balance(divider, event.currentTarget);
          return;
        }
        const delta = dividerKeyStep(event, divider.vertical);
        if (!delta) return;
        const worker = drag.current ?? begin(divider, event.currentTarget);
        if (!worker || worker.pointer_id !== null || worker.divider.path !== divider.path) return;
        event.preventDefault();
        schedule(worker, worker.latest_position + delta);
        if (!worker.running && worker.pending === null) finish(worker);
      },
    };
  }
  return { handlers, preview, resize_control };
}
