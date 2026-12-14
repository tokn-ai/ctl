import { useLayoutEffect, useState } from "react";
import type { SessionView } from "../../lib/types";
import { createdSplitTerminal } from "./createdSplitTerminal";
import type { PaneFocusRequest } from "./terminalLocation";

interface SplitFocus {
  session_key: string;
  view_id: string;
  revision: string;
  source_id: string;
  source_pane?: HTMLElement;
  focus_request?: PaneFocusRequest | null;
  created_id?: string;
}

/** A view event can mount the shell before the split reply, or vice versa.
 * Only a local reply can nominate a pane, and the pane must finish attaching. */
export function useSplitFocus(
  session_key: string, view: SessionView | null, focused: string | undefined,
  enabled: boolean, focus_request?: PaneFocusRequest | null,
) {
  const [pending, setPending] = useState<SplitFocus | null>(null);

  function begin(before: SessionView, source_id: string, axis: "horizontal" | "vertical", source_pane?: HTMLElement) {
    const request: SplitFocus = {
      session_key, source_id, source_pane, focus_request, view_id: before.view_id,
      revision: String(BigInt(before.revision) + 1n),
    };
    setPending(request);
    return (reply?: SessionView) => {
      const created_id = reply && createdSplitTerminal(before, reply, source_id, axis);
      setPending((current) => {
        if (current !== request) return current;
        return created_id ? { ...request, created_id } : null;
      });
    };
  }

  const valid = pending && enabled && pending.session_key === session_key &&
    pending.view_id === view?.view_id && pending.source_id === focused && pending.focus_request === focus_request &&
    (pending.created_id ? view.revision === pending.revision : BigInt(view.revision) <= BigInt(pending.revision));

  useLayoutEffect(() => {
    if (!pending) return;
    const cancel = () => setPending(null);
    if (!valid) { cancel(); return; }
    // Restoring the original pane as the menu closes is expected. Any later
    // typing, click or navigation wins over a delayed connection.
    const moved = (event: FocusEvent) => {
      if (event.target instanceof Node && !pending.source_pane?.contains(event.target)) cancel();
    };
    document.addEventListener("focusin", moved);
    document.addEventListener("pointerdown", cancel, true);
    document.addEventListener("keydown", cancel, true);
    document.addEventListener("paste", cancel, true);
    window.addEventListener("blur", cancel);
    return () => {
      document.removeEventListener("focusin", moved);
      document.removeEventListener("pointerdown", cancel, true);
      document.removeEventListener("keydown", cancel, true);
      document.removeEventListener("paste", cancel, true);
      window.removeEventListener("blur", cancel);
    };
  }, [pending, valid]);

  return { begin, target: valid ? pending.created_id : undefined, clear: () => setPending(null) };
}
