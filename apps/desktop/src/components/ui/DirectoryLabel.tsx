import { memo } from "react";
import { directoryParts } from "../../lib/directory";
import "./DirectoryLabel.css";

interface Props {
  directory: string;
  label?: string;
  class_name?: string;
  id?: string;
}

/** Let native ellipsis drop whole parents and only clip characters inside an oversized leaf. */
export const DirectoryLabel = memo(function DirectoryLabel({ directory, label, class_name, id }: Props) {
  const parents = directoryParts(directory, label);
  const leaf = parents.pop();
  return (
    <span className={class_name ? `directory-label ${class_name}` : "directory-label"} id={id} title={directory}>
      <bdi dir="ltr">{parents.map((part, index) => <span key={index}>{part}</span>)}{leaf}</bdi>
    </span>
  );
});
