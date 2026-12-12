import { useLayoutEffect, useState, useSyncExternalStore } from "react";
import type { XtermRenderer } from "../../features/terminal/XtermRenderer";
import { TerminalFindBar } from "./TerminalFindBar";

export function TerminalFind({ renderer, on_dismiss }: {
  renderer: XtermRenderer;
  on_dismiss(): void;
}) {
  const [query, setQuery] = useState(() => ({
    term: renderer.getFindSelection(), case_sensitive: false, whole_word: false,
  }));
  const result = useSyncExternalStore(renderer.subscribeFind, renderer.getFindStatus);
  useLayoutEffect(() => {
    renderer.find(query);
  }, [renderer, query]);
  useLayoutEffect(() => () => renderer.clearFind(), [renderer]);

  return <TerminalFindBar
    query={query}
    result={result}
    on_query_change={setQuery}
    on_previous={() => renderer.navigateFind(-1)}
    on_next={() => renderer.navigateFind(1)}
    on_seek={(position) => renderer.seekFind(position)}
    on_close={() => {
      on_dismiss();
      renderer.focus();
    }}
  />;
}
