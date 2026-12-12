/** All terms must match, but they may occur in different fields and in any order. */
export function searchTerms(query: string, locale?: string) {
  const normalized = query.normalize("NFKC").trim().toLocaleLowerCase(locale);
  if (!normalized) return null;
  const terms = normalized.split(/\s+/);
  return (...fields: (string | null | undefined)[]) => {
    const text = fields.join(" ").normalize("NFKC").toLocaleLowerCase(locale);
    return terms.every((term) => text.includes(term));
  };
}
