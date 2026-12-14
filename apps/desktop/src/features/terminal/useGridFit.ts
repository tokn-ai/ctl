import { useEffectEvent, useLayoutEffect, useRef, useState } from "react";
import type { TerminalSize } from "../../lib/types";
import type { GridTextFit } from "./gridTextFit";
import { useTerminalTextSize } from "./TerminalAppearanceContext";
import { MIN_TEXT_SIZE, type TextSizeAction } from "./terminalTextSize";
import type { ViewportMode } from "./useViewportModes";
import type { XtermRenderer } from "./XtermRenderer";

export interface GridFitControl extends GridTextFit {
  enabled: boolean;
  can_shrink: boolean;
  toggle(): void;
  adjust(action: TextSizeAction): void;
}

interface Measurement extends GridTextFit {
  key: string;
  preferred: number;
}

function canShrink(fit: Measurement | null) {
  return !!fit && fit.preferred > MIN_TEXT_SIZE && fit.size < fit.preferred;
}

/** Measure only the visible local grid. Fixed also offers a quick Scale action on overflow. */
export function useGridFit(
  renderer: Pick<XtermRenderer, "observeGridFit"> | null, session_key: string | null, grid: TerminalSize | null,
  open_session_keys: ReadonlySet<string>, mode: ViewportMode, select: (mode: "fixed" | "scale") => void,
): GridFitControl | undefined {
  const { size: preferred, adjust } = useTerminalTextSize();
  const [fit, setFit] = useState<Measurement | null>(null);
  const latest = useRef<Measurement | null>(null);
  const { columns, rows } = grid ?? {};
  const available = !!(renderer && session_key && open_session_keys.has(session_key) && mode !== "resize" && columns && rows);
  const enabled = available && mode === "scale";

  const measure = useEffectEvent((next: Measurement) => {
    const previous = latest.current;
    latest.current = next;
    // In Fixed only the availability of Scale affects the footer.
    // Keep the exact size ready for a click without repainting on every resize.
    if (enabled ? next.size !== previous?.size || next.clipped !== previous.clipped
      : canShrink(previous) !== canShrink(next)) setFit(next);
  });

  useLayoutEffect(() => {
    // Keep the current font steady while a shared grid resize is measured.
    if (!available || latest.current?.key !== session_key || latest.current.preferred !== preferred) {
      latest.current = null;
      setFit(null);
    }
    if (!available) return;
    // An old measurement can arrive after we switch back to the same tab.
    let active = true;
    const stop = renderer.observeGridFit({ columns, rows }, preferred, (next) => {
      if (active) measure({ ...next, key: session_key, preferred });
    });
    return () => { active = false; stop(); };
  }, [renderer, session_key, available, columns, rows, preferred]);

  // Scale can be selected from the layout menu or the footer.
  useLayoutEffect(() => {
    if (enabled) setFit(latest.current);
  }, [enabled]);

  if (!available) return;
  const measured = fit?.key === session_key && fit.preferred === preferred ? fit : null;
  const applied = enabled ? measured : null;
  return {
    enabled, can_shrink: canShrink(measured), size: applied?.size ?? preferred, clipped: applied?.clipped ?? false,
    toggle: () => select(enabled ? "fixed" : "scale"),
    adjust: (action) => {
      if (enabled) select("fixed");
      adjust(action, applied?.size);
    },
  };
}
