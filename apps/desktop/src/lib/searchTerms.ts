function foldSearchText(text: string, locale?: string) {
  return text.normalize("NFKC").toLocaleLowerCase(locale);
}

/** Index distinct terms by their folded spelling, retaining the first spelling for display. */
function searchWords(query: string, locale?: string) {
  const words = new Map<string, string>();
  for (const word of query.trim().split(/\s+/)) {
    for (const term of foldSearchText(word, locale).split(/\s+/)) {
      if (term && !words.has(term)) words.set(term, word);
    }
  }
  return words;
}

/** All terms must match, but they may occur in different fields and in any order. */
export function searchTerms(query: string, locale?: string) {
  const terms = [...searchWords(query, locale).keys()];
  if (!terms.length) return null;
  return (...fields: (string | null | undefined)[]) => {
    const text = foldSearchText(fields.join(" "), locale);
    return terms.every((term) => text.includes(term));
  };
}

/**
 * Visible fields explain matches first. For hidden fields return only the
 * words the user typed, never the surrounding command or SSH settings.
 * A null result means at least one term did not match.
 */
export function searchWithContext<Field extends string>(query: string, fields: readonly Field[], locale?: string) {
  const words = searchWords(query, locale);
  if (!words.size) return null;
  return (visible: (string | undefined)[], context?: Partial<Record<Field, string | null>>) => {
    const text = foldSearchText(visible.join(" "), locale);
    const missing = new Map(words);
    for (const word of missing.keys()) {
      if (text.includes(word)) missing.delete(word);
    }
    const matches: { field: Field; terms: string }[] = [];
    for (const field of fields) {
      if (!missing.size) break;
      const value = context?.[field];
      if (!value) continue;
      const hidden = foldSearchText(value, locale);
      const found: string[] = [];
      for (const [word, original] of missing) {
        if (!hidden.includes(word)) continue;
        missing.delete(word);
        found.push(original);
      }
      if (found.length) matches.push({ field, terms: found.join(" ") });
    }
    return missing.size ? null : matches;
  };
}

let graphemes: Intl.Segmenter | undefined;

export interface SearchRange {
  start: number;
  end: number;
}

/** Keep a whole phrase together, otherwise mark each term nearest the end of the label. */
export function searchRanges(text: string, query: string, locale?: string): SearchRange[] {
  const phrase = foldSearchText(query, locale).trim();
  if (!phrase) return [];
  const normalized = foldSearchText(text, locale);
  const terms = normalized.includes(phrase) ? [phrase] : new Set(phrase.split(/\s+/));
  const hits: SearchRange[] = [];
  for (const term of terms) {
    const start = normalized.lastIndexOf(term);
    if (start >= 0) hits.push({ start, end: start + term.length });
  }
  if (!hits.length) return [];
  hits.sort((a, b) => a.start - b.start);

  // A normalized match may start inside a ligature or a joined emoji.
  // Map folded UTF-16 offsets to the original graphemes once for all hits.
  if (/[^\x00-\x7f]/.test(text)) {
    graphemes ??= new Intl.Segmenter();
    const original: SearchRange[] = [];
    for (const { index, segment } of graphemes.segment(text)) {
      const range = { start: index, end: index + segment.length };
      const length = foldSearchText(segment, locale).length;
      for (let i = 0; i < length; i++) original.push(range);
    }
    for (const hit of hits) {
      hit.start = original[hit.start].start;
      hit.end = original[hit.end - 1].end;
    }
  }

  const ranges: SearchRange[] = [];
  for (const hit of hits) {
    const previous = ranges[ranges.length - 1];
    if (previous && hit.start < previous.end) previous.end = Math.max(previous.end, hit.end);
    else ranges.push(hit);
  }
  return ranges;
}
