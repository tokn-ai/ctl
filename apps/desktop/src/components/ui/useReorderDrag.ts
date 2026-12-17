import { useCallback, useEffect, useLayoutEffect, useRef, useState, type MouseEvent, type PointerEvent } from "react";

interface Source {
  key: string;
  trigger: HTMLElement;
}

export interface ReorderPlacement {
  anchor_key: string;
  side: "before" | "after";
}

export interface ReorderDrag extends Source {
  list: HTMLDivElement;
  x: number;
  y: number;
}

interface Gesture extends ReorderDrag {
  pointer: number;
  start_x: number;
  start_y: number;
  started: boolean;
  frame: number | null;
}

interface Options {
  axis: "horizontal" | "vertical";
  source(target: Element): Source | null;
  placement(drag: ReorderDrag): ReorderPlacement | null;
  on_drop?(key: string, placement: ReorderPlacement): void;
}

function insideList(bounds: DOMRect, x: number, y: number): boolean {
  return x >= bounds.left && x <= bounds.right && y >= bounds.top && y <= bounds.bottom;
}

function edgeScroll({ list, x, y }: ReorderDrag, vertical: boolean): number {
  if (vertical ? list.scrollHeight <= list.clientHeight : list.scrollWidth <= list.clientWidth) return 0;
  const bounds = list.getBoundingClientRect();
  if (!insideList(bounds, x, y)) return 0;
  const start = vertical ? bounds.top : bounds.left;
  const end = vertical ? bounds.bottom : bounds.right;
  const position = vertical ? y : x;
  const edge = Math.min(36, (end - start) / 3);
  if (edge <= 0) return 0;
  const penetration = Math.max(0, edge - Math.min(position - start, end - position));
  return Math.sign(position - (start + end) / 2) * Math.ceil(16 * penetration / edge);
}

/** Share pointer capture, click suppression and edge scrolling across the
 * tab strip and sidebar. Each list decides which rows are valid neighbors. */
export function useReorderDrag({ axis, source, placement: locate, on_drop }: Options) {
  const vertical = axis === "vertical";
  const offset = vertical ? "scrollTop" : "scrollLeft";
  const drag = useRef<Gesture | null>(null);
  const suppress_pointer_click = useRef(false);
  const [preview, setPreview] = useState<{ key: string; placement: ReorderPlacement | null } | null>(null);

  const releaseDrag = useCallback(() => {
    const current = drag.current;
    if (!current) return false;
    drag.current = null;
    if (current.frame !== null) cancelAnimationFrame(current.frame);
    if (current.trigger.hasPointerCapture?.(current.pointer)) current.trigger.releasePointerCapture(current.pointer);
    return true;
  }, []);

  const cancel = useCallback(() => {
    if (!releaseDrag()) return false;
    suppress_pointer_click.current = true;
    setPreview(null);
    return true;
  }, [releaseDrag]);

  useEffect(() => {
    const cancelOnEscape = (event: globalThis.KeyboardEvent) => {
      if (event.key === "Escape" && cancel()) {
        event.preventDefault();
        event.stopPropagation();
      }
    };
    window.addEventListener("blur", cancel);
    window.addEventListener("keydown", cancelOnEscape, true);
    return () => {
      window.removeEventListener("blur", cancel);
      window.removeEventListener("keydown", cancelOnEscape, true);
      releaseDrag();
    };
  }, [cancel, releaseDrag]);

  useLayoutEffect(() => {
    const current = drag.current;
    if (current && (!on_drop || !current.list.contains(current.trigger) || current.trigger.matches(':disabled, [aria-disabled="true"]') ||
      source(current.trigger)?.key !== current.key)) cancel();
  });

  function dropPlacement(current: Gesture) {
    return insideList(current.list.getBoundingClientRect(), current.x, current.y) ? locate(current) : null;
  }

  function updatePreview(current: Gesture) {
    const placement = dropPlacement(current);
    setPreview((previous) => previous?.key === current.key &&
      previous.placement?.anchor_key === placement?.anchor_key && previous.placement?.side === placement?.side
      ? previous : { key: current.key, placement });
  }

  function scrollAtEdge(current: Gesture) {
    if (current.frame !== null || !edgeScroll(current, vertical)) return;
    current.frame = requestAnimationFrame(() => {
      current.frame = null;
      if (drag.current !== current) return;
      const previous = current.list[offset];
      current.list[offset] += edgeScroll(current, vertical);
      if (current.list[offset] !== previous) {
        updatePreview(current);
        scrollAtEdge(current);
      }
    });
  }

  function updatePosition(current: Gesture, event: PointerEvent<HTMLDivElement>) {
    current.x = event.clientX;
    current.y = event.clientY;
    current.started ||= Math.hypot(current.x - current.start_x, current.y - current.start_y) >= 6;
    if (current.started) {
      suppress_pointer_click.current = true;
      event.preventDefault();
    }
  }

  return {
    preview,
    handlers: {
      onPointerDown(event: PointerEvent<HTMLDivElement>) {
        if (event.button !== 0 || event.isPrimary === false) return;
        // Touch can keep its native swipe-to-scroll behavior in the list.
        if (drag.current) cancel();
        suppress_pointer_click.current = false;
        if (!on_drop || event.pointerType === "touch" || event.ctrlKey ||
          !(event.target instanceof Element) || !event.currentTarget.contains(event.target)) return;
        const item = source(event.target);
        if (!item || item.trigger.matches(':disabled, [aria-disabled="true"]')) return;
        const { key, trigger } = item;
        const { pointerId: pointer, clientX: x, clientY: y } = event;
        drag.current = { key, trigger, pointer, list: event.currentTarget, start_x: x, start_y: y, x, y, started: false, frame: null };
        try { trigger.setPointerCapture?.(pointer); }
        catch { releaseDrag(); }
      },
      onPointerMove(event: PointerEvent<HTMLDivElement>) {
        const current = drag.current;
        if (!current || current.pointer !== event.pointerId) return;
        updatePosition(current, event);
        if (current.started) {
          updatePreview(current);
          scrollAtEdge(current);
        }
      },
      onPointerUp(event: PointerEvent<HTMLDivElement>) {
        const current = drag.current;
        if (!current || current.pointer !== event.pointerId) return;
        updatePosition(current, event);
        const placement = current.started ? dropPlacement(current) : null;
        const trigger_bounds = current.trigger.getBoundingClientRect();
        if (!current.started && trigger_bounds.width > 0 && !insideList(trigger_bounds, current.x, current.y)) {
          suppress_pointer_click.current = true;
        }
        releaseDrag();
        setPreview(null);
        if (placement) on_drop?.(current.key, placement);
      },
      onPointerCancel(event: PointerEvent<HTMLDivElement>) {
        if (drag.current?.pointer === event.pointerId) cancel();
      },
      onLostPointerCapture(event: PointerEvent<HTMLDivElement>) {
        if (drag.current?.pointer === event.pointerId) cancel();
      },
      onClickCapture(event: MouseEvent<HTMLDivElement>) {
        if (event.detail > 0 && suppress_pointer_click.current) {
          suppress_pointer_click.current = false;
          event.preventDefault();
          event.stopPropagation();
        }
      },
    },
  };
}
