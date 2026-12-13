import { useLayoutEffect, useState } from "react";
import type { TerminalSize } from "../../lib/types";
import type { GridTextFit } from "./gridTextFit";
import { useTerminalTextSize } from "./TerminalAppearanceContext";
import type { TextSizeAction } from "./terminalTextSize";
import type { XtermRenderer } from "./XtermRenderer";

export interface GridFitControl extends GridTextFit {
  enabled: boolean;
  toggle(): void;
  adjust(action: TextSizeAction): void;
}

/** Fit belongs to the visible fixed grid. Its transient size is never saved. */
export function useGridFit(
  renderer: Pick<XtermRenderer, "observeGridFit"> | null, session_key: string | null, grid: TerminalSize | null,
): GridFitControl | undefined {
  const { size: preferred, adjust } = useTerminalTextSize();
  const [fit, setFit] = useState<(GridTextFit & { key: string }) | null>(null);
  const { columns, rows } = grid ?? {};
  const available = !!(renderer && session_key && columns && rows);
  const enabled = available && fit?.key === session_key;

  useLayoutEffect(() => {
    if (!enabled) {
      setFit(null);
      return;
    }
    return renderer.observeGridFit({ columns, rows }, preferred, ({ size, clipped }) => {
      setFit((previous) => previous?.key === session_key && (previous.size !== size || previous.clipped !== clipped)
        ? { key: session_key, size, clipped } : previous);
    });
  }, [renderer, session_key, enabled, columns, rows, preferred]);

  if (!available) return;
  const size = enabled ? fit.size : preferred;
  return {
    enabled, size, clipped: enabled && fit.clipped,
    toggle: () => setFit(enabled ? null : { key: session_key, size: preferred, clipped: false }),
    adjust: (action) => {
      setFit(null);
      adjust(action, enabled ? size : undefined);
    },
  };
}
