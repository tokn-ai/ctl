import "./TabHostLabel.css";

interface Props {
  host: string;
  offset?: number;
}

/** Clip the repeated prefix from the left and the rest from the right. */
export function TabHostLabel({ host, offset }: Props) {
  if (!offset) return host;
  return (
    <span className="tab-host-label">
      <span dir="rtl"><bdi>{host.slice(0, offset)}</bdi></span>
      {offset < host.length && <bdi>{host.slice(offset)}</bdi>}
    </span>
  );
}
