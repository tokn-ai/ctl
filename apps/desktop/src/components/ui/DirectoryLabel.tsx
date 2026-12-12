import { memo } from "react";
import { directoryParts } from "../../lib/directory";
import "./DirectoryLabel.css";

interface Props {
  directory: string;
  /** The shortest suffix that tells this directory apart from its peers. */
  distinct_suffix?: string;
  keep_start?: boolean;
  class_name?: string;
}

/** Let native ellipsis drop whole parents and only clip characters inside an oversized leaf. */
export const DirectoryLabel = memo(function DirectoryLabel({ directory, distinct_suffix, keep_start, class_name }: Props) {
  const parents = directoryParts(directory, distinct_suffix);
  const leaf = parents.pop();
  // If several paths end in the same folders, hiding the first folder of
  // the distinguishing suffix would make their labels identical again.
  const first = distinct_suffix ? parents.shift() : undefined;
  const tail = <bdi dir="ltr">{parents.map((part, index) => <span key={index}>{part}</span>)}{leaf}</bdi>;
  return (
    <span className={class_name ? `directory-label ${class_name}` : "directory-label"}
      data-keep-start={keep_start || undefined}
      title={distinct_suffix ? undefined : directory}>
      {first ? <>
        <span className="directory-label directory-first"><bdi dir="ltr">{first}</bdi></span>
        <span className="directory-label">{tail}</span>
      </> : tail}
    </span>
  );
});
