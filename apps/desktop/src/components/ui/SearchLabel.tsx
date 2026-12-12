import { useLocale } from "../../features/i18n/LocaleContext";
import { searchFragment } from "../../lib/searchTerms";
import "./SearchLabel.css";

interface Props {
  text: string;
  query: string;
}

export function SearchLabel({ text, query }: Props) {
  const { locale } = useLocale();
  const fragment = query && searchFragment(text, query, locale);
  return fragment ? <SearchMatch {...fragment} /> : text;
}

/** Keep the match and its nearest context visible when the label is too long. */
export function SearchMatch({ before, match, after }: NonNullable<ReturnType<typeof searchFragment>>) {
  return (
    <span className="search-label" dir="ltr">
      {before && <span dir="rtl"><bdi>{before}</bdi></span>}
      <mark className="search-match">{match}</mark>
      {after && <span>{after}</span>}
    </span>
  );
}
