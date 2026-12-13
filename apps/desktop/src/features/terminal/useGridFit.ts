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

/** Remember each open grid's choice, but only measure the visible fixed grid. */
export function useGridFit(
  renderer: Pick<XtermRenderer, "observeGridFit"> | null, session_key: string | null, grid: TerminalSize | null,
  open_session_keys: ReadonlySet<string>, resize_with_window: boolean,
): GridFitControl | undefined {
  const { size: preferred, adjust } = useTerminalTextSize();
  const [fitted, setFitted] = useState(() => new Set<string>());
  const [fit, setFit] = useState<(GridTextFit & { key: string }) | null>(null);
  const { columns, rows } = grid ?? {};
  const available = !!(renderer && session_key && open_session_keys.has(session_key) && !resize_with_window && columns && rows);
  const enabled = available && fitted.has(session_key);

  useLayoutEffect(() => {
    const keep = [...fitted].filter((key) => open_session_keys.has(key) && !(key === session_key && resize_with_window));
    if (keep.length !== fitted.size) setFitted(new Set(keep));
  }, [fitted, open_session_keys, session_key, resize_with_window]);

  useLayoutEffect(() => {
    // Keep the current font steady while a shared grid resize is measured.
    setFit((previous) => enabled && previous?.key === session_key ? previous : null);
    if (!enabled) return;
    // An old measurement can arrive after we switch back to the same tab.
    let active = true;
    const stop = renderer.observeGridFit({ columns, rows }, preferred, ({ size, clipped }) => {
      if (!active) return;
      setFit((previous) => previous?.key === session_key && previous.size === size && previous.clipped === clipped
        ? previous : { key: session_key, size, clipped });
    });
    return () => { active = false; stop(); };
  }, [renderer, session_key, enabled, columns, rows, preferred]);

  if (!available) return;
  const measured = enabled && fit?.key === session_key ? fit : null;
  const setEnabled = (value: boolean) => {
    setFitted((previous) => {
      const next = new Set(previous);
      if (value) next.add(session_key);
      else next.delete(session_key);
      return next;
    });
  };
  return {
    enabled, size: measured?.size ?? preferred, clipped: measured?.clipped ?? false,
    toggle: () => setEnabled(!enabled),
    adjust: (action) => {
      if (enabled) setEnabled(false);
      adjust(action, measured?.size);
    },
  };
}
