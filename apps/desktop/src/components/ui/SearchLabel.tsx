import { Fragment } from "react";
import { useLocale } from "../../features/i18n/LocaleContext";
import { searchRanges, type SearchRange } from "../../lib/searchTerms";
import "./SearchLabel.css";

interface Props {
  text: string;
  query?: string;
  /** First character that distinguishes this label from nearby labels. */
  offset?: number;
}

export function SearchLabel({ text, query, offset }: Props) {
  const { locale } = useLocale();
  const hits = query ? searchRanges(text, query, locale) : [];
  // A highlighted phrase crossing the boundary takes precedence over clipping.
  if (!offset || hits.some(({ start, end }) => start < offset && end > offset)) {
    return <SearchMatches text={text} ranges={hits} />;
  }
  const prefix = hits.filter(({ end }) => end <= offset);
  const suffix = hits.slice(prefix.length).map(({ start, end }) => ({ start: start - offset, end: end - offset }));
  // Keep the beginning of the name when the difference starts a new word.
  // Inside a word or number, keep the preceding characters together instead.
  const boundary = /\s/.test(text[offset]) || /[-_./:]/.test(text[offset - 1]);
  return (
    <span className="distinct-label" dir="ltr">
      <span dir={boundary ? "ltr" : "rtl"}>
        <bdi><SearchMatches text={text.slice(0, offset)} ranges={prefix} /></bdi>
      </span>
      {offset < text.length && <bdi><SearchMatches text={text.slice(offset)} ranges={suffix} /></bdi>}
    </span>
  );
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
