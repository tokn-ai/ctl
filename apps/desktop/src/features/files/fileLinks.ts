import type { FileLink } from "../../lib/types";
import { previewLanguage } from "./previewLanguage";

const named_file = /^(?:README|LICENSE|COPYING|NOTICE|Makefile|Dockerfile|Containerfile|Gemfile|Justfile)$/i;
const trailing_punctuation = /[.,;!:]+$/;
const token_delimiter = /[\s<>"'`|()[\]{}]+/;

export function isHtmlFile(path: string): boolean {
  return /\.html?$/i.test(path);
}

export function isHtmlPage(file: FileLink): boolean {
  return !file.source_only && file.line === null && file.column === null && isHtmlFile(file.path);
}

function positive(value: string | undefined): number | null {
  if (!value) return null;
  const parsed = Number(value);
  return Number.isSafeInteger(parsed) && parsed > 0 && parsed <= 0xffff_ffff ? parsed : null;
}

/** Decode a heading fragment once, after separating it from the file path. */
export function decodeMarkdownAnchor(value: string): string | null {
  try {
    const anchor = decodeURIComponent(value);
    return anchor && !/[\u0000-\u001f\u007f-\u009f#/\\:]/.test(anchor) ? anchor : null;
  } catch { return null; }
}

/** File URLs always refer to the terminal's host; they never select another host. */
export function parseFileLink(value: string, source: "terminal" | "markdown" = "terminal"): FileLink | null {
  if (!value || value.trim() !== value || /[\u0000-\u001f\u007f-\u009f]/.test(value)) return null;
  // Diagnostics may put the source location just outside a quoted filename.
  const quoted = source === "terminal" && /^(["'])(.+)\1(#\S+|:\d+(?::\d+)?)$/.exec(value);
  if (quoted) value = quoted[2] + quoted[3];
  if (/^(?:https?|ftp|ssh|mailto|data|javascript|vbscript):/i.test(value)) return null;
  let path = value;
  const file_url = /^file:\/\//i.test(value);
  let named_host = false;
  let hash = "";
  if (file_url) {
    try {
      const url = new URL(value);
      if (url.protocol !== "file:" || url.username || url.password || url.port || url.search) return null;
      named_host = !!url.hostname;
      path = decodeURIComponent(url.pathname);
      hash = url.hash;
      if (/^\/[A-Za-z]:\//.test(path)) path = path.slice(1);
    } catch { return null; }
  } else {
    // Hashes in directory names and escaped %23 in Markdown are literal.
    const basename = Math.max(path.lastIndexOf("/"), path.lastIndexOf("\\")) + 1;
    const first = path.indexOf("#", basename);
    if (first >= 0) {
      const index = source === "markdown" || previewLanguage(path.slice(0, first)) === "markdown" ? first : path.lastIndexOf("#");
      hash = path.slice(index);
      path = path.slice(0, index);
    }
  }
  const fragment = (file_url ? /^#L?(\d+)(?::(\d+))?$/ : /^#L(\d+)(?::(\d+))?$/).exec(hash);
  // Outside Markdown, a hash in a terminal filename is literal.
  if (hash && !fragment && !file_url && source === "terminal" && previewLanguage(path) !== "markdown") {
    path += hash;
    hash = "";
  }
  const suffix = /:(\d+)(?::(\d+))?$/.exec(path);
  if (suffix && hash) return null;
  if (suffix) path = path.slice(0, suffix.index);
  const location = fragment ?? suffix;
  const line = positive(location?.[1]);
  const column = positive(location?.[2]);
  if (location && (!line || location[2] && !column)) return null;
  // Markdown destinations are URI-encoded, including relative paths. Split
  // the location first so an escaped # stays part of the filename.
  if (source === "markdown" && !file_url) {
    try { path = decodeURIComponent(path); } catch { return null; }
  }
  let anchor: string | null = null;
  if (hash && !fragment) {
    if (previewLanguage(path) === "markdown") {
      anchor = decodeMarkdownAnchor(hash.slice(1));
      if (!anchor) return null;
    } else {
      if (file_url) return null;
      try { path += decodeURIComponent(hash); } catch { return null; }
    }
  }
  if (/^[A-Za-z][A-Za-z\d+.-]*:/.test(path) && !/^[A-Za-z]:[\\/]/.test(path)) return null;
  if (!file_url && path.includes(":") && !/^[A-Za-z]:[\\/]/.test(path)) return null;
  if (!path || /[\u0000-\u001f\u007f-\u009f]/.test(path)) return null;
  const file: FileLink = { path, line, column };
  if (anchor) file.anchor = anchor;
  if (named_host && isHtmlPage(file)) file.source_only = true;
  return file;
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
  const right = after.trimStart().split(token_delimiter, 1)[0]?.replace(trailing_punctuation, "");
  if (!left || !right || !/[/\\]/.test(left)) return false;
  const file = parseFileLink(left + right);
  if (!file) return false;
  // An absolute or explicitly relative path starts a new reference.
  if (/^(?:[/\\]|(?:~|\.{1,2})[/\\]|[A-Za-z]:[/\\]|[A-Za-z][\w+.-]*:\/\/)/.test(right)) return false;
  if (/[/\\]$/.test(left)) {
    return /[/\\.]/.test(right) || /^[\p{L}\p{N}_-]+$/u.test(right) && after.trim() === right;
  }
  // Inside a basename, indentation or end padding and a filename suffix
  // distinguish a likely continuation from two complete paths or prose.
  const basename = left.split(/[/\\]/).pop()!;
  if (named_file.test(basename) || /[.:]/.test(basename) || /[/\\]/.test(right)) return false;
  return /\.\w+$/.test(file.path) &&
    (before.endsWith(" ") || /^\s/.test(after) || /[-_]$/.test(basename));
}

/** Conservative candidates; the file service confirms existence before preview. */
export function detectFileLinks(text: string): DetectedFileLink[] {
  const found: DetectedFileLink[] = [];
  const tokens = /(?:"([^"\r\n]+)"|'([^'\r\n]+)')(#[^\s<>"'`|()[\]{}]+|:\d+(?::\d+)?)?|[^\s<>"'`|()[\]{}]+/g;
  for (const match of text.matchAll(tokens)) {
    // Keep both quotes in the hit area when the suffix follows them.
    const quoted = match[3] ? undefined : match[1] ?? match[2];
    const token = (quoted ?? match[0]).replace(trailing_punctuation, "");
    if (!token || /^(?:https?:\/\/|[\w.+-]+@)/i.test(token)) continue;
    const file = parseFileLink(token);
    if (!file || !(file.anchor || /[/\\]/.test(file.path) || /(?:^|\.)[\w-]+\.[\w-]+$/.test(file.path) || /^\.[\w-]+$/.test(file.path) || named_file.test(file.path) || isHtmlFile(file.path))) continue;
    const start = match.index! + (quoted === undefined ? 0 : 1);
    found.push({ text: token, start, end: start + token.length, file });
    if (found.length === 32) break;
  }
  return found;
}
