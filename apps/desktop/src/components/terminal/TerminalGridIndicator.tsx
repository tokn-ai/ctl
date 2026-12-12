import { useEffect, useRef, useState } from "react";
import type { TerminalSize } from "../../lib/types";
import "./TerminalGridIndicator.css";

// Mount once per visible attachment. Its first confirmed grid is the baseline,
// even when the previously selected tab had different dimensions.
export function TerminalGridIndicator({ columns, rows }: Pick<TerminalSize, "columns" | "rows">) {
  const previous = useRef({ columns, rows });
  const [visible, setVisible] = useState(false);

  useEffect(() => {
    if (previous.current.columns === columns && previous.current.rows === rows) return;
    previous.current = { columns, rows };
    setVisible(true);
    const timer = window.setTimeout(() => setVisible(false), 750);
    return () => window.clearTimeout(timer);
  }, [columns, rows]);

  // Layout exposes the current size on demand. Avoid announcing every step
  // of a continuous resize over a screen reader's terminal output.
  return visible ? (
    <div className="terminal-grid-indicator" aria-hidden="true">
      {columns} × {rows}
    </div>
  ) : null;
}
