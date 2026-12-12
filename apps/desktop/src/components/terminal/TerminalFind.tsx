import { useEffect, useState, useSyncExternalStore } from "react";
import type { XtermRenderer } from "../../features/terminal/XtermRenderer";
import { TerminalFindBar } from "./TerminalFindBar";

export function TerminalFind({ renderer, on_dismiss }: {
  renderer: XtermRenderer;
  on_dismiss(): void;
}) {
  const [query, setQuery] = useState({ term: "", case_sensitive: false });
  const result = useSyncExternalStore(renderer.subscribeFind, renderer.getFindStatus);
  useEffect(() => () => renderer.clearFind(), [renderer]);

  return <TerminalFindBar
    query={query}
    result={result}
    on_query_change={(next) => {
      setQuery(next);
      renderer.find(next.term, next.case_sensitive);
    }}
    on_previous={() => renderer.navigateFind(-1)}
    on_next={() => renderer.navigateFind(1)}
    on_close={() => {
      on_dismiss();
      renderer.focus();
    }}
  />;
}
