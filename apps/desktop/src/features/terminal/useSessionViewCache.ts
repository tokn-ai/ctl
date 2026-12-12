import { useCallback, useEffect, useState } from "react";
import type { SessionSummary, SessionView } from "../../lib/types";

interface CachedView {
  session: SessionSummary;
  view: SessionView;
  focused_id?: string;
}

function retainFocus(previous: CachedView | undefined, view: SessionView) {
  if (previous?.view.view_id !== view.view_id) return;
  return view.panes.some((pane) => pane.terminal_id === previous.focused_id) ? previous.focused_id : undefined;
}

/** Local selection has the same lifetime as the open session and its mounted panes. */
export function useSessionViewCache(
  key: string, session: SessionSummary | null, view: SessionView | null, open_session_keys?: ReadonlySet<string>,
) {
  const [entries, setEntries] = useState(new Map<string, CachedView>());
  const cached = entries.get(key);
  const current_view = view ?? cached?.view ?? null;
  const focused_id = current_view && retainFocus(cached, current_view);

  useEffect(() => {
    if (!session || !view || view.session_id !== session.session_id) return;
    setEntries((previous) => new Map(previous).set(key, {
      session, view, focused_id: retainFocus(previous.get(key), view),
    }));
  }, [key, session, view]);
  useEffect(() => {
    if (!open_session_keys) return;
    setEntries((previous) => {
      if ([...previous.keys()].every((key) => open_session_keys.has(key))) return previous;
      return new Map([...previous].filter(([key]) => open_session_keys.has(key)));
    });
  }, [open_session_keys]);

  const updateBackground = useCallback((owner: string, next: SessionView) => {
    setEntries((previous) => {
      const entry = previous.get(owner);
      if (!entry || (entry.view.view_id === next.view_id && BigInt(next.revision) < BigInt(entry.view.revision))) return previous;
      return new Map(previous).set(owner, { ...entry, view: next, focused_id: retainFocus(entry, next) });
    });
  }, []);

  function setFocusedId(id: string | null) {
    if (!id || !session || !current_view) return;
    setEntries((previous) => {
      const entry = previous.get(key);
      // The first focus event can precede the effect that caches this view.
      if (entry?.view.view_id === current_view.view_id && entry.focused_id === id) return previous;
      return new Map(previous).set(key, { session, view: current_view, focused_id: id });
    });
  }

  const rendered_views = new Map(entries);
  if (session && current_view) rendered_views.set(key, { session, view: current_view, focused_id: focused_id ?? undefined });
  return { current_view, focused_id, setFocusedId, updateBackground, rendered_views };
}
