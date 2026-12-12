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

/** Focus a matching phrase, or the longest term when the query spans several fields. */
export function searchFragment(text: string, query: string, locale?: string) {
  const phrase = foldSearchText(query, locale).trim();
  if (!phrase) return null;
  const normalized = foldSearchText(text, locale);
  let term = normalized.includes(phrase) ? phrase : "";
  if (!term) {
    for (const word of phrase.split(/\s+/)) {
      if (word.length > term.length && normalized.includes(word)) term = word;
    }
  }
  if (!term) return null;
  const from = normalized.lastIndexOf(term);
  const to = from + term.length;
  let start = from;
  let end = to;

  // A normalized offset can land inside a ligature or a decomposed character.
  // Resolve the original boundaries only for non-ASCII matches.
  if (/[^\x00-\x7f]/.test(text)) {
    graphemes ??= new Intl.Segmenter();
    let offset = 0;
    for (const { index, segment } of graphemes.segment(text)) {
      const next = offset + foldSearchText(segment, locale).length;
      if (offset <= from && from < next) start = index;
      if (to <= next) {
        end = index + segment.length;
        break;
      }
      offset = next;
    }
  }
  return { before: text.slice(0, start), match: text.slice(start, end), after: text.slice(end) };
}
