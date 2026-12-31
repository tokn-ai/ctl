import { useEffect, useRef, useState, type PointerEvent } from "react";
import { createPortal } from "react-dom";
import { useLocale } from "../../features/i18n/LocaleContext";
import type { FloatBounds } from "../../lib/types";

type Gesture = {
  pointer: number;
  x: number;
  y: number;
  canvas: HTMLElement;
  rect: DOMRect;
  resize: boolean;
};

interface Props {
  bounds: FloatBounds;
  at_top: boolean;
  at_right: boolean;
  at_bottom: boolean;
  on_change(bounds: FloatBounds): void;
  on_configure(): void;
}

function movedBounds(start: Gesture, bounds: FloatBounds, event: PointerEvent): FloatBounds {
  const deltaX = Math.round(100 * (event.clientX - start.x) / start.rect.width);
  const deltaY = Math.round(100 * (event.clientY - start.y) / start.rect.height);
  const { left, top, width, height } = bounds;
  if (start.resize) return {
    left, top,
    width: Math.max(1, Math.min(100 - left, width + deltaX)),
    height: Math.max(1, Math.min(100 - top, height + deltaY)),
  };
  return {
    left: Math.max(0, Math.min(100 - width, left + deltaX)),
    top: Math.max(0, Math.min(100 - height, top + deltaY)),
    width, height,
  };
}

/** Preview locally. Send one guarded placement on release so dragging never floods remote PTYs. */
export function FloatingPaneHandles({ bounds, at_top, at_right, at_bottom, on_change, on_configure }: Props) {
  const { t } = useLocale();
  const drag = useRef<Gesture | null>(null);
  const [preview, setPreview] = useState<{ canvas: HTMLElement; bounds: FloatBounds }>();
  function cancel() {
    drag.current = null;
    setPreview(undefined);
  }
  useEffect(() => {
    if (!preview) return;
    function escape(event: KeyboardEvent) {
      if (event.key !== "Escape") return;
      event.preventDefault();
      event.stopPropagation();
      cancel();
    }
    window.addEventListener("keydown", escape, true);
    window.addEventListener("blur", cancel);
    return () => {
      window.removeEventListener("keydown", escape, true);
      window.removeEventListener("blur", cancel);
    };
  }, [preview?.canvas]);

  function handlers(resize: boolean) {
    const label = t(resize ? "pane.resize_float" : "pane.move_float");
    return {
      "aria-label": label,
      title: label,
      onPointerDown(event: PointerEvent<HTMLButtonElement>) {
        if (drag.current || event.button !== 0 || !event.isPrimary) return;
        const canvas = event.currentTarget.closest<HTMLElement>(".view-panes");
        const rect = canvas?.getBoundingClientRect();
        if (!canvas || !rect?.width || !rect.height) return;
        event.stopPropagation();
        event.preventDefault();
        event.currentTarget.setPointerCapture(event.pointerId);
        drag.current = { x: event.clientX, y: event.clientY, canvas, rect, pointer: event.pointerId, resize };
        setPreview({ canvas, bounds });
      },
      onPointerMove(event: PointerEvent<HTMLButtonElement>) {
        const start = drag.current;
        if (start?.pointer !== event.pointerId) return;
        setPreview({ canvas: start.canvas, bounds: movedBounds(start, bounds, event) });
      },
      onPointerUp(event: PointerEvent<HTMLButtonElement>) {
        const start = drag.current;
        if (start?.pointer !== event.pointerId) return;
        cancel();
        const next = movedBounds(start, bounds, event);
        if (resize && next.width === bounds.width && next.height === bounds.height) on_configure();
        else on_change(next);
      },
      onPointerCancel: cancel,
      onLostPointerCapture: cancel,
    };
  }
  return <>
    <button type="button" className="float-grip" data-inside={at_top || undefined}
      {...handlers(false)} onClick={(event) => { if (!event.detail) on_configure(); }}>
      <svg width="22" height="8" viewBox="0 0 22 8" aria-hidden="true" fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round">
        <path d="M2 2.5h18M2 5.5h18" />
      </svg>
    </button>
    <button type="button" className="float-resize" data-right={at_right || undefined} data-bottom={at_bottom || undefined}
      {...handlers(true)} onClick={(event) => { if (!event.detail) on_configure(); }}>
      <svg width="12" height="12" viewBox="0 0 12 12" aria-hidden="true" fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round">
        <path d="M2 10l8-8M6.5 10L10 6.5" />
      </svg>
    </button>
    {preview && createPortal(<div aria-hidden="true" className="float-preview" style={{
      left: preview.bounds.left + "%", top: preview.bounds.top + "%",
      width: preview.bounds.width + "%", height: preview.bounds.height + "%",
    }} />, preview.canvas)}
  </>;
}
