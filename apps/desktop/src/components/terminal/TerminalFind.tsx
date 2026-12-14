import { useLayoutEffect, useState, useSyncExternalStore } from "react";
import type { XtermRenderer } from "../../features/terminal/XtermRenderer";
import type { FindDraft } from "../../features/terminal/useSessionFind";
import { TerminalFindBar } from "./TerminalFindBar";

export function TerminalFind({ renderer, draft, on_dismiss }: {
  renderer: XtermRenderer;
  draft: FindDraft;
  on_dismiss(): void;
}) {
  const [focus_on_mount] = useState(() => !draft.current);
  const [query, setQuery] = useState(() => draft.current?.query ?? ({
    term: renderer.getFindSelection(), case_sensitive: false, whole_word: false,
  }));
  const result = useSyncExternalStore(renderer.subscribeFind, renderer.getFindStatus);
  useLayoutEffect(() => {
    const range = draft.current?.query === query ? draft.current.range : undefined;
    draft.current = { query, range };
    if (range) renderer.find(query, range);
    else renderer.find(query);
  }, [renderer, query, draft]);
  useLayoutEffect(() => {
    if (draft.current && !result.searching && result.current && result === renderer.getFindStatus()) {
      draft.current.range = renderer.getFindRange();
    }
  }, [renderer, result, draft]);
  useLayoutEffect(() => () => renderer.clearFind(), [renderer]);

  return <TerminalFindBar
    focus_on_mount={focus_on_mount}
    query={query}
    result={result}
    on_query_change={setQuery}
    on_previous={() => renderer.navigateFind(-1)}
    on_next={() => renderer.navigateFind(1)}
    on_jump={(position) => renderer.jumpToFindMatch(position)}
    on_seek={(position) => renderer.seekFind(position)}
    on_close={() => {
      on_dismiss();
      renderer.focus();
    }}
  />;
}
