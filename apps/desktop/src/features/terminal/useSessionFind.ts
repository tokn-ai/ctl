import { createRef, useEffect, useState, type RefObject } from "react";
import type { IBufferRange } from "@xterm/xterm";
import type { SessionView } from "../../lib/types";
import type { TerminalFindQuery } from "./terminalFind";

export type FindDraft = RefObject<{ query: Required<TerminalFindQuery>; range?: IBufferRange } | null>;

interface Search {
  view_id?: string;
  terminal_id?: string;
  draft: FindDraft;
}

interface Options {
  session_key: string;
  terminal_id?: string;
  open_session_keys?: ReadonlySet<string>;
  views: ReadonlyMap<string, { view: SessionView }>;
}

/** Remember only open queries. Keystrokes and the search index stay local to the mounted bar. */
export function useSessionFind({ session_key, terminal_id, open_session_keys, views }: Options) {
  const [searches, setSearches] = useState(new Map<string, Search>());
  const current = searches.get(session_key);
  const view_id = views.get(session_key)?.view.view_id;
  const draft = current && current.terminal_id === terminal_id && (!current.view_id || current.view_id === view_id)
    ? current.draft : null;

  useEffect(() => {
    if (!searches.size) return;
    const stale = [...searches].filter(([key, search]) => {
      if (open_session_keys && !open_session_keys.has(key)) return true;
      const view = views.get(key)?.view;
      if (search.view_id && view && view.view_id !== search.view_id) return true;
      if (search.terminal_id && view && !view.panes.some((pane) => pane.terminal_id === search.terminal_id)) return true;
      return key === session_key && search.terminal_id !== terminal_id;
    });
    if (!stale.length) return;
    setSearches((previous) => {
      const next = new Map(previous);
      for (const [key, search] of stale) if (next.get(key) === search) next.delete(key);
      return next;
    });
  }, [open_session_keys, searches, session_key, terminal_id, views]);

  function open() {
    setSearches((previous) => new Map(previous).set(session_key, { view_id, terminal_id, draft: createRef() }));
  }
  function close() {
    setSearches((previous) => {
      if (!previous.has(session_key)) return previous;
      const next = new Map(previous);
      next.delete(session_key);
      return next;
    });
  }
  return { draft, open, close };
}
