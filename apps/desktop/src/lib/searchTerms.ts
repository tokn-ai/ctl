function fold(text: string, locale?: string) {
  return text.normalize("NFKC").toLocaleLowerCase(locale);
}

/** All terms must match, but they may occur in different fields and in any order. */
export function searchTerms(query: string, locale?: string) {
  const normalized = fold(query, locale).trim();
  if (!normalized) return null;
  const terms = normalized.split(/\s+/);
  return (...fields: (string | null | undefined)[]) => {
    const text = fold(fields.join(" "), locale);
    return terms.every((term) => text.includes(term));
  };
}

let graphemes: Intl.Segmenter | undefined;

/** Focus a matching phrase, or the longest term when the query spans several fields. */
export function searchFragment(text: string, query: string, locale?: string) {
  const phrase = fold(query, locale).trim();
  if (!phrase) return null;
  const normalized = fold(text, locale);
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
      const next = offset + fold(segment, locale).length;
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
