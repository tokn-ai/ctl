import { useCallback, useEffect, useState } from "react";
import type { SessionSummary, SessionView } from "../../lib/types";
import { retainedPanes } from "./retainedPanes";

interface PaneFocus {
  focused_id?: string;
  previous_id?: string;
}

export interface ViewObservation {
  session_key: string;
  view: SessionView | null;
  ended_ids: ReadonlySet<string>;
}

export const NO_EXITED_PANES: ReadonlySet<string> = new Set();

interface CachedView extends PaneFocus {
  session: SessionSummary;
  view: SessionView;
  ended_ids: ReadonlySet<string>;
}

function retainFocus(entry: CachedView | undefined, view: SessionView): PaneFocus {
  const initial = view.panes[0]?.terminal_id;
  if (!entry || entry.view.view_id !== view.view_id) return { focused_id: initial };
  const present = (id?: string) => view.panes.some((pane) => pane.terminal_id === id);
  const focused_id = present(entry.focused_id) ? entry.focused_id : initial;
  const previous_id = entry.previous_id !== focused_id && present(entry.previous_id) ? entry.previous_id : undefined;
  return { focused_id, previous_id };
}

/** Local selection has the same lifetime as the open session and its mounted panes. */
export function useSessionViewCache(
  key: string, session: SessionSummary | null, observation: ViewObservation | null, open_session_keys?: ReadonlySet<string>,
) {
  const [entries, setEntries] = useState(new Map<string, CachedView>());
  const cached = entries.get(key);
  const view = observation?.view;
  const current_view = view ?? cached?.view ?? null;
  const ended_ids = observation?.ended_ids ?? cached?.ended_ids ?? NO_EXITED_PANES;
  const focus = current_view ? retainFocus(cached, current_view) : {};

  useEffect(() => {
    if (!session || !view || view.session_id !== session.session_id) return;
    setEntries((previous) => new Map(previous).set(key, {
      session, view, ended_ids, ...retainFocus(previous.get(key), view),
    }));
  }, [key, session, view, ended_ids]);
  useEffect(() => {
    if (!open_session_keys) return;
    setEntries((previous) => {
      if ([...previous.keys()].every((key) => open_session_keys.has(key))) return previous;
      return new Map([...previous].filter(([key]) => open_session_keys.has(key)));
    });
  }, [open_session_keys]);

  const updateBackground = useCallback((owner: string, next: SessionView, promotion?: { primary?: SessionSummary }) => {
    setEntries((previous) => {
      const entry = previous.get(owner);
      if (!entry || (entry.view.view_id === next.view_id && BigInt(next.revision) < BigInt(entry.view.revision))) return previous;
      // Explicit moves transfer their renderer. An ordinary exit leaves its
      // final screen available when the user returns to this tab.
      const retained = promotion ? null : retainedPanes(entry.view, next);
      const view = retained?.view ?? next;
      const focus = retainFocus(entry, view);
      if (focus.previous_id && retained?.ended_ids.has(focus.previous_id)) focus.previous_id = undefined;
      return new Map(previous).set(owner, {
        session: promotion?.primary ?? entry.session, view, ended_ids: retained?.ended_ids ?? NO_EXITED_PANES, ...focus,
      });
    });
  }, []);

  function setFocusedId(id: string | null) {
    if (!session || !current_view || !id || !current_view.panes.some((pane) => pane.terminal_id === id)) return;
    setEntries((previous) => {
      const entry = previous.get(key);
      // The first focus event can precede the effect that caches this view.
      if (entry?.view.view_id === current_view.view_id && entry.focused_id === id) return previous;
      const { focused_id, previous_id } = retainFocus(entry, current_view);
      return new Map(previous).set(key, {
        session, view: current_view, ended_ids, focused_id: id, previous_id: id === focused_id ? previous_id : focused_id,
      });
    });
  }

  const rendered_views = new Map(entries);
  if (session && current_view) rendered_views.set(key, { session, view: current_view, ended_ids, ...focus });
  return { current_view, ended_ids, ...focus, setFocusedId, updateBackground, rendered_views };
}
