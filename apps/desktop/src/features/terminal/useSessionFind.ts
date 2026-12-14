import { createRef, useEffect, useState, type RefObject } from "react";
import type { IBufferRange } from "@xterm/xterm";
import type { SessionView } from "../../lib/types";
import type { TerminalFindQuery } from "./terminalFind";
import { paneKey } from "./terminalLocation";

export type FindDraft = RefObject<{ query: Required<TerminalFindQuery>; range?: IBufferRange } | null>;

interface Search {
  session_key: string;
  view_id?: string;
  terminal_id?: string;
  draft: FindDraft;
}

interface Options {
  session_key: string;
  session_view_id?: string;
  terminal_id?: string;
  open_session_keys?: ReadonlySet<string>;
  views: ReadonlyMap<string, { view: SessionView }>;
}

function retainedSearch(search: Search, options: Options): Search | null {
  const { session_key, terminal_id, view_id } = search;
  if (options.open_session_keys && !options.open_session_keys.has(session_key)) return null;
  const view = options.views.get(session_key)?.view;
  const active = session_key === options.session_key;
  const attachment_view = active ? options.session_view_id : undefined;
  if (view_id && ((view && view.view_id !== view_id) || (attachment_view && attachment_view !== view_id))) return null;
  // Before the first layout arrives, only the root can be identified.
  // Once known, membership in the layout outlives focus and zoom changes.
  if (view && terminal_id) {
    if (!view.panes.some((pane) => pane.terminal_id === terminal_id)) return null;
  } else if (active && terminal_id !== options.terminal_id) return null;
  const owner = view?.view_id ?? attachment_view;
  return !view_id && owner ? { ...search, view_id: owner } : search;
}

/** Only the active pane mounts Find. Other open panes retain a query and range, never an index. */
export function useSessionFind(options: Options) {
  const { session_key, terminal_id, session_view_id, views } = options;
  const [searches, setSearches] = useState(() => new Map<string, Search>());
  const pane_key = paneKey(session_key, terminal_id);
  const current = searches.get(pane_key);
  const draft = current ? retainedSearch(current, options)?.draft ?? null : null;

  useEffect(() => {
    let next = searches;
    for (const [key, search] of searches) {
      const retained = retainedSearch(search, options);
      if (retained === search) continue;
      if (next === searches) next = new Map(searches);
      if (retained) next.set(key, retained);
      else next.delete(key);
    }
    if (next !== searches) setSearches((previous) => previous === searches ? next : previous);
  }, [options, searches]);

  function open() {
    const view_id = views.get(session_key)?.view.view_id ?? session_view_id;
    setSearches((previous) => new Map(previous).set(pane_key, { session_key, view_id, terminal_id, draft: createRef() }));
  }
  function close() {
    setSearches((previous) => {
      if (!current || previous.get(pane_key)?.draft !== current.draft) return previous;
      const next = new Map(previous);
      next.delete(pane_key);
      return next;
    });
  }
  return { pane_key, draft, open, close };
}
