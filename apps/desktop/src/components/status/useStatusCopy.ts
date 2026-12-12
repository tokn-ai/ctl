import { useEffect, useRef, useState } from "react";
import type { StatusField } from "./statusItems";

type CopyResult = "status.copied" | "status.copy_failed" | "session.clipboard_unavailable";

/** Copy exactly what the shell reported. Display labels may be abbreviated. */
export function useStatusCopy() {
  const [feedback, setFeedback] = useState<{ field: StatusField; result: CopyResult } | null>(null);
  const request = useRef(0);
  useEffect(() => {
    if (!feedback) return;
    const timer = window.setTimeout(() => setFeedback(null), 2500);
    return () => window.clearTimeout(timer);
  }, [feedback]);

  async function copy(field: StatusField) {
    if (!field.raw) return;
    const generation = ++request.current;
    setFeedback(null);
    let result: CopyResult = "session.clipboard_unavailable";
    try {
      if (navigator.clipboard?.writeText) {
        await navigator.clipboard.writeText(field.raw);
        result = "status.copied";
      }
    } catch {
      result = "status.copy_failed";
    }
    if (request.current === generation) setFeedback({ field, result });
  }

  function resultFor(field: StatusField) {
    return feedback?.field.name === field.name && feedback.field.raw === field.raw ? feedback.result : null;
  }

  return { copy, resultFor };
}
