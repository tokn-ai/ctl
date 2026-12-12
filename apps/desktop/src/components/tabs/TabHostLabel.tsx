import { useLocale } from "../../features/i18n/LocaleContext";
import { searchRanges } from "../../lib/searchTerms";
import { SearchMatches } from "../ui/SearchLabel";
import "./TabHostLabel.css";

interface Props {
  host: string;
  offset?: number;
  query?: string;
}

/** Clip the repeated prefix from the left and the rest from the right. */
export function TabHostLabel({ host, offset, query }: Props) {
  const { locale } = useLocale();
  const hits = query ? searchRanges(host, query, locale) : [];
  // Keep the distinguishing suffix visible unless a match itself spans the split.
  if (!offset || hits.some(({ start, end }) => start < offset && end > offset)) {
    return <SearchMatches text={host} ranges={hits} />;
  }
  const prefix = hits.filter(({ end }) => end <= offset);
  const suffix = hits.slice(prefix.length).map(({ start, end }) => ({ start: start - offset, end: end - offset }));
  return (
    <span className="tab-host-label">
      <span dir="rtl"><bdi><SearchMatches text={host.slice(0, offset)} ranges={prefix} /></bdi></span>
      {offset < host.length && <bdi><SearchMatches text={host.slice(offset)} ranges={suffix} /></bdi>}
    </span>
  );
}
