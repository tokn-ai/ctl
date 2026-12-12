import { useEffect, useState, useSyncExternalStore } from "react";
import type { XtermRenderer } from "../../features/terminal/XtermRenderer";
import { TerminalFindBar } from "./TerminalFindBar";

export function TerminalFind({ renderer, on_dismiss }: {
  renderer: XtermRenderer;
  on_dismiss(): void;
}) {
  const [term, setTerm] = useState("");
  const result = useSyncExternalStore(renderer.subscribeFind, renderer.getFindStatus);
  useEffect(() => () => renderer.clearFind(), [renderer]);

  return <TerminalFindBar
    term={term}
    result={result}
    on_term_change={(next) => {
      setTerm(next);
      renderer.find(next);
    }}
    on_previous={() => renderer.navigateFind(-1)}
    on_next={() => renderer.navigateFind(1)}
    on_close={() => {
      on_dismiss();
      renderer.focus();
    }}
  />;
}
