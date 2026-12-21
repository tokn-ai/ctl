import { memo, useEffect, useState, type ReactNode } from "react";
import type { Highlight } from "./highlight";

interface CodeProps {
  text: string;
  language: string;
  line?: number | null;
}

function lineRange(text: string, line: number) {
  let start = 0;
  for (let current = 1; current < line; current++) {
    const next = text.indexOf("\n", start);
    if (next < 0) return null;
    start = next + 1;
  }
  const next = text.indexOf("\n", start);
  const end = next < 0 ? text.length : next > start && text[next - 1] === "\r" ? next - 1 : next;
  return { start, end };
}

export const PreviewCode = memo(function PreviewCode({ text, language, line }: CodeProps) {
  const [result, setResult] = useState<{ text: string; language: string; tokens: Highlight[] } | null>(null);
  useEffect(() => {
    // Display the location immediately. Load grammars only for code previews
    // and keep very large files readable without tokenizing them.
    if (!language || !text || text.length > 256 * 1024) return;
    let disposed = false;
    let cancel: (() => void) | undefined;
    void import("./highlightClient").then(({ requestHighlight }) => {
      if (disposed) return;
      cancel = requestHighlight(language, text, (tokens) => setResult({ text, language, tokens }));
    }).catch(() => { /* Workers may be unavailable. Keep the plain preview. */ });
    return () => { disposed = true; cancel?.(); };
  }, [language, text]);

  const tokens = result?.text === text && result.language === language ? result.tokens : [];
  function renderRange(start: number, end: number) {
    if (start === end) return null;
    if (!tokens.length) return text.slice(start, end);
    const children: ReactNode[] = [];
    let cursor = start;
    for (const token of tokens) {
      if (token.start >= end) break;
      if (token.end <= start) continue;
      if (cursor < token.start) children.push(text.slice(cursor, token.start));
      cursor = Math.min(end, token.end);
      children.push(<span key={token.start} className={token.class_name}>{text.slice(Math.max(token.start, start), cursor)}</span>);
    }
    if (cursor < end) children.push(text.slice(cursor, end));
    return children;
  }

  const range = line && lineRange(text, line);
  return <code>{range ? <>
    {renderRange(0, range.start)}
    <mark className="file-preview-target">{renderRange(range.start, range.end)}</mark>
    {renderRange(range.end, text.length)}
  </> : renderRange(0, text.length)}</code>;
});
