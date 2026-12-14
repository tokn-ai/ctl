import { useEffectEvent, useLayoutEffect, useRef, useState } from "react";
import type { TerminalSize } from "../../lib/types";
import type { GridTextFit } from "./gridTextFit";
import { useTerminalTextSize } from "./TerminalAppearanceContext";
import { MIN_TEXT_SIZE, type TextSizeAction } from "./terminalTextSize";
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

/** Remember each open grid's choice, but only measure the visible fixed grid. */
export function useGridFit(
  renderer: Pick<XtermRenderer, "observeGridFit"> | null, session_key: string | null, grid: TerminalSize | null,
  open_session_keys: ReadonlySet<string>, resize_with_window: boolean,
): GridFitControl | undefined {
  const { size: preferred, adjust } = useTerminalTextSize();
  const [fitted, setFitted] = useState(() => new Set<string>());
  const [fit, setFit] = useState<Measurement | null>(null);
  const latest = useRef<Measurement | null>(null);
  const { columns, rows } = grid ?? {};
  const available = !!(renderer && session_key && open_session_keys.has(session_key) && !resize_with_window && columns && rows);
  const enabled = available && fitted.has(session_key);

  useLayoutEffect(() => {
    const keep = [...fitted].filter((key) => open_session_keys.has(key) && !(key === session_key && resize_with_window));
    if (keep.length !== fitted.size) setFitted(new Set(keep));
  }, [fitted, open_session_keys, session_key, resize_with_window]);

  const measure = useEffectEvent((next: Measurement) => {
    const previous = latest.current;
    latest.current = next;
    // While unchecked only the availability of Fit affects the footer.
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

  if (!available) return;
  const measured = fit?.key === session_key && fit.preferred === preferred ? fit : null;
  const applied = enabled ? measured : null;
  const setEnabled = (value: boolean) => {
    if (value) setFit(latest.current);
    setFitted((previous) => {
      const next = new Set(previous);
      if (value) next.add(session_key);
      else next.delete(session_key);
      return next;
    });
  };
  return {
    enabled, can_shrink: canShrink(measured), size: applied?.size ?? preferred, clipped: applied?.clipped ?? false,
    toggle: () => setEnabled(!enabled),
    adjust: (action) => {
      if (enabled) setEnabled(false);
      adjust(action, applied?.size);
    },
  };
}
