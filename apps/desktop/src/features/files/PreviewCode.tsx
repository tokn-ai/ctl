import { memo, useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from "react";
import type { Highlight } from "./highlight";

interface CodeProps {
  text: string;
  language: string;
  line?: number | null;
}

// A preview can hold a million newlines. Keep only a few pages of numbers
// in the gutter and leave the original, selectable code in one <pre>.
const page_lines = 256;
const line_height = 20;

function lineCount(text: string) {
  let count = text.endsWith("\n") ? 0 : 1;
  for (let i = text.indexOf("\n"); i >= 0; i = text.indexOf("\n", i + 1)) count++;
  return count;
}

function LineNumbers({ count, line }: { count: number; line?: number | null }) {
  const gutter = useRef<HTMLSpanElement>(null);
  const [page, setPage] = useState(0);
  useLayoutEffect(() => {
    const scroll = gutter.current?.closest(".file-preview-content");
    if (!scroll || count <= page_lines * 2) return;
    const update = () => setPage(Math.floor(scroll.scrollTop / (line_height * page_lines)));
    update();
    scroll.addEventListener("scroll", update, { passive: true });
    return () => scroll.removeEventListener("scroll", update);
  }, [count]);

  const offset = Math.max(0, page - 1) * page_lines;
  const last = Math.min(count, offset + page_lines * 3);
  const numbers = Array.from({ length: last - offset }, (_, index) => offset + index + 1);
  const selected = line && line > offset && line <= last ? line - offset - 1 : -1;
  return <span ref={gutter} className="file-preview-gutter" aria-hidden="true"
    style={{ paddingTop: offset * line_height, minWidth: `${String(count).length}ch` }}>
    {selected < 0 ? numbers.join("\n") : <>
      {selected > 0 && numbers.slice(0, selected).join("\n") + "\n"}
      <span className="file-preview-line-number">{line}</span>
      {selected < numbers.length - 1 && "\n" + numbers.slice(selected + 1).join("\n")}
    </>}
  </span>;
}

export const SourcePreview = memo(function SourcePreview({ text, language, line }: CodeProps) {
  const count = useMemo(() => lineCount(text), [text]);
  // A final newline normally terminates the last line. An explicit link to
  // the following empty line also creates a visible marker there.
  const rows = text.endsWith("\n") && line === count + 1 ? line : count;
  return <div className="file-preview-source" style={{ lineHeight: `${line_height}px` }}>
    {text && <LineNumbers key={rows} count={rows} line={line} />}
    <pre className="file-preview-code"><PreviewCode text={text} language={language} line={line} /></pre>
  </div>;
});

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
