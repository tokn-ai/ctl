import type { FileLink } from "../../lib/types";

const named_file = /^(?:README|LICENSE|COPYING|NOTICE|Makefile|Dockerfile|Containerfile|Gemfile|Justfile)$/i;
const token_delimiter = /[\s<>"'`|()[\]{}]+/;

function positive(value: string | undefined): number | null {
  if (!value) return null;
  const parsed = Number(value);
  return Number.isSafeInteger(parsed) && parsed > 0 && parsed <= 0xffff_ffff ? parsed : null;
}

/** File URLs always refer to the terminal's host; they never select another host. */
export function parseFileLink(value: string): FileLink | null {
  if (!value || value.trim() !== value || /[\u0000-\u001f\u007f-\u009f]/.test(value)) return null;
  if (/^(?:https?|ftp|ssh|mailto|data|javascript|vbscript):/i.test(value)) return null;
  let path = value;
  const file_url = /^file:\/\//i.test(value);
  let line: number | null = null;
  let column: number | null = null;
  if (file_url) {
    try {
      const url = new URL(value);
      if (url.protocol !== "file:" || url.username || url.password || url.port || url.search) return null;
      path = decodeURIComponent(url.pathname);
      const fragment = /^#L?(\d+)(?::(\d+))?$/.exec(url.hash);
      if (url.hash && !fragment) return null;
      line = positive(fragment?.[1]);
      column = positive(fragment?.[2]);
      if (fragment && (!line || fragment[2] && !column)) return null;
      if (/^\/[A-Za-z]:\//.test(path)) path = path.slice(1);
    } catch { return null; }
  }
  const location = /:(\d+)(?::(\d+))?$/.exec(path);
  if (location) {
    line = positive(location[1]);
    column = positive(location[2]);
    if (!line || location[2] && !column) return null;
    path = path.slice(0, location.index);
  }
  if (/^[A-Za-z][A-Za-z\d+.-]*:/.test(path) && !/^[A-Za-z]:[\\/]/.test(path)) return null;
  if (!file_url && path.includes(":") && !/^[A-Za-z]:[\\/]/.test(path)) return null;
  if (!path || /[\u0000-\u001f\u007f-\u009f]/.test(path)) return null;
  return { path, line, column };
}

export interface DetectedFileLink {
  text: string;
  start: number;
  end: number;
  file: FileLink;
}

/** Some tools print their own line breaks inside paths. Require a path-shaped
 * continuation before discarding the break and its surrounding padding. */
export function looksLikePathContinuation(before: string, after: string): boolean {
  const left = before.trimEnd().split(token_delimiter).pop();
  const right = after.trimStart().split(token_delimiter, 1)[0]?.replace(/[.,;!]+$/, "");
  if (!left || !right || !/[/\\]/.test(left) || !parseFileLink(left + right)) return false;
  // An absolute or explicitly relative path starts a new reference.
  if (/^(?:[/\\]|(?:~|\.{1,2})[/\\]|[A-Za-z]:[/\\]|[A-Za-z][\w+.-]*:\/\/)/.test(right)) return false;
  if (/[/\\]$/.test(left)) {
    return /[/\\.]/.test(right) || /^[\p{L}\p{N}_-]+$/u.test(right) && after.trim() === right;
  }
  // Inside a basename, indentation or end padding and a filename suffix
  // distinguish a likely continuation from two complete paths or prose.
  const basename = left.split(/[/\\]/).pop()!;
  if (named_file.test(basename) || /[.:]/.test(basename) || /[/\\]/.test(right)) return false;
  return /\.\w+(?::\d+(?::\d+)?)?$/.test(right) &&
    (before.endsWith(" ") || /^\s/.test(after) || /[-_]$/.test(basename));
}

/** Conservative candidates; the file service confirms existence before preview. */
export function detectFileLinks(text: string): DetectedFileLink[] {
  const found: DetectedFileLink[] = [];
  const tokens = /(?:"([^"\r\n]+)"|'([^'\r\n]+)'|[^\s<>"'`|()[\]{}]+)/g;
  for (const match of text.matchAll(tokens)) {
    const quoted = match[1] ?? match[2];
    const token = (quoted ?? match[0]).replace(/[.,;!]+$/, "");
    if (!token || /^(?:https?:\/\/|[\w.+-]+@)/i.test(token)) continue;
    const file = parseFileLink(token);
    if (!file || !(/[/\\]/.test(file.path) || /(?:^|\.)[\w-]+\.[\w-]+$/.test(file.path) || /^\.[\w-]+$/.test(file.path) || named_file.test(file.path))) continue;
    const start = match.index! + (quoted === undefined ? 0 : 1);
    found.push({ text: token, start, end: start + token.length, file });
    if (found.length === 32) break;
  }
  return found;
}
