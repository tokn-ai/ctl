import { Fragment } from "react";
import { useLocale } from "../../features/i18n/LocaleContext";
import { searchRanges, type SearchRange } from "../../lib/searchTerms";
import "./SearchLabel.css";

export function SearchLabel({ text, query }: { text: string; query: string }) {
  const { locale } = useLocale();
  return query ? <SearchMatches text={text} ranges={searchRanges(text, query, locale)} /> : text;
}

/** Clip the gaps between matches before shrinking the highlighted words. */
export function SearchMatches({ text, ranges }: { text: string; ranges: readonly SearchRange[] }) {
  const last = ranges[ranges.length - 1];
  if (!last) return text;
  return (
    <span className="search-label" dir="ltr" data-multiple={ranges.length > 1 || undefined}>
      {ranges.map(({ start, end }, index) => {
        const gap = text.slice(ranges[index - 1]?.end ?? 0, start);
        return <Fragment key={start}>
          {gap && <span dir="rtl"><bdi>{gap}</bdi></span>}
          <mark className="search-match">{text.slice(start, end)}</mark>
        </Fragment>;
      })}
      {last.end < text.length && <span>{text.slice(last.end)}</span>}
    </span>
  );
}
