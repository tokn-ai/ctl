import { memo } from "react";
import { useLocale } from "../../features/i18n/LocaleContext";
import { directoryParts, isWindowsDirectory } from "../../lib/directory";
import { searchRanges } from "../../lib/searchTerms";
import { SearchMatches } from "./SearchLabel";
import "./DirectoryLabel.css";

interface Props {
  directory: string;
  query?: string;
  /** The shortest suffix that tells this directory apart from its peers. */
  distinct_suffix?: string;
  keep_start?: boolean;
  class_name?: string;
}

function folderRun(parts: string[], ending?: string) {
  return <bdi dir="ltr">{parts.map((part, index) => <span key={index}>{part}</span>)}{ending}</bdi>;
}

/** Let native ellipsis drop whole folders before clipping the primary text. */
export const DirectoryLabel = memo(function DirectoryLabel({ directory, distinct_suffix, keep_start, class_name, query }: Props) {
  const { locale } = useLocale();
  const className = class_name ? `directory-label ${class_name}` : "directory-label";
  const hits = query ? searchRanges(directory, query, locale) : [];
  if (hits.length > 1) {
    return <span className={className} title={directory}><SearchMatches text={directory} ranges={hits} /></span>;
  }
  if (hits.length) {
    const { start, end } = hits[0];
    const before = directory.slice(0, start);
    const separator = before.match(isWindowsDirectory(directory) ? /[\\/]+$/ : /\/+$/)?.[0] ?? "";
    const prefix = before.slice(0, before.length - separator.length);
    const suffix = directoryParts(directory, directory.slice(end));
    const leaf = suffix.pop();
    return (
      <span className={className} title={directory}>
        {before && <span className="directory-label directory-before">
          {folderRun(directoryParts(directory, prefix), separator)}
        </span>}
        <mark className="search-match" dir="ltr">{directory.slice(start, end)}</mark>
        {end < directory.length && <span className="directory-label">{folderRun(suffix, leaf)}</span>}
      </span>
    );
  }
  const parents = directoryParts(directory, distinct_suffix);
  const leaf = parents.pop();
  // If several paths end in the same folders, hiding the first folder of
  // the distinguishing suffix would make their labels identical again.
  const first = distinct_suffix ? parents.shift() : undefined;
  const tail = folderRun(parents, leaf);
  return (
    <span className={className}
      data-keep-start={keep_start || undefined}
      title={distinct_suffix ? undefined : directory}>
      {first ? <>
        <span className="directory-label directory-first"><bdi dir="ltr">{first}</bdi></span>
        <span className="directory-label">{tail}</span>
      </> : tail}
    </span>
  );
});
