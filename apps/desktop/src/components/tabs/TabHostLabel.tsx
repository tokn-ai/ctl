import { useLocale } from "../../features/i18n/LocaleContext";
import { searchFragment } from "../../lib/searchTerms";
import { SearchMatch } from "../ui/SearchLabel";
import "./TabHostLabel.css";

interface Props {
  host: string;
  offset?: number;
  query?: string;
}

/** Clip the repeated prefix from the left and the rest from the right. */
export function TabHostLabel({ host, offset, query }: Props) {
  const { locale } = useLocale();
  const hit = query && searchFragment(host, query, locale);
  if (!offset) return hit ? <SearchMatch {...hit} /> : host;
  // Keep the distinguishing suffix visible, unless the match itself spans the split.
  const start = hit ? hit.before.length : 0;
  const end = hit ? start + hit.match.length : 0;
  if (hit && start < offset && end > offset) return <SearchMatch {...hit} />;
  return (
    <span className="tab-host-label">
      <span dir="rtl"><bdi>{hit && end <= offset
        ? <SearchMatch {...hit} after={host.slice(end, offset)} /> : host.slice(0, offset)}</bdi></span>
      {offset < host.length && <bdi>{hit && start >= offset
        ? <SearchMatch {...hit} before={host.slice(offset, start)} /> : host.slice(offset)}</bdi>}
    </span>
  );
}
