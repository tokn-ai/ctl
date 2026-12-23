import type { ReactNode } from "react";

const paths = {
  shield: <path d="M12 2 3.5 5.5v5C3.5 16 7 20 12 22c5-2 8.5-6 8.5-11.5v-5z" />,
  shield_check: <path d="M12 2 3.5 5.5v5C3.5 16 7 20 12 22c5-2 8.5-6 8.5-11.5v-5zM8 12l2.5 2.5L16 9" />,
  link: <path d="m9 15 6-6m-4 9-1.5 1.5a5 5 0 0 1-7-7L6 9m7-3 1.5-1.5a5 5 0 0 1 7 7L18 15" />,
  edit: <path d="m15 5 4 4M4 16 17 3a2.83 2.83 0 0 1 4 4L8 20l-5 1z" />,
  archive: <><rect x="3" y="3" width="18" height="5" rx="1" /><path d="M5 8v13h14V8M10 12h4" /></>,
  undo: <path d="m8 4-5 5 5 5M3 9h12a5 5 0 0 1 0 10h-4" />,
  activity: <path d="M3 12h4l3-8 4 16 3-8h4" />,
  compact_rows: <path d="M4 5h16M4 10h16M4 15h16M4 20h16" />,
  info: <><circle cx="12" cy="12" r="9" /><path d="M12 11v6" /><circle cx="12" cy="7" r="1" stroke="none" fill="currentColor" /></>,
  key: <><circle cx="8" cy="8" r="5" /><path d="m12 12 9 9m-4-4 3-3m-6 0 3-3" /><circle cx="7" cy="7" r="1" stroke="none" fill="currentColor" /></>,
  terminal: <><rect x="3" y="4" width="18" height="16" rx="2" /><path d="m7 9 3 3-3 3m6 0h4" /></>,
  tasks: <><rect x="5" y="3" width="14" height="18" rx="2" /><path d="m8 8 1 1 2-2m2 1h3m-8 6 1 1 2-2m2 1h3" /></>,
  ports: <><path d="M5 4H3v16h2M19 4h2v16h-2M7 9h10m-3-3 3 3-3 3M17 15H7m3-3-3 3 3 3" /></>,
  vpn: <><path d="M11 21a9 9 0 1 1 10-10M3 12h10M12 3c-4 4-4 14 0 18M12 3c2 2 3 4 3 7" /><rect x="14" y="15" width="8" height="7" rx="1" /><path d="M16 15v-2a2 2 0 0 1 4 0v2" /></>,
  server: <><rect x="3" y="3" width="18" height="7" rx="1" /><rect x="3" y="14" width="18" height="7" rx="1" /><path d="M11 6.5h6m-6 11h6" /><g stroke="none" fill="currentColor"><circle cx="7" cy="6.5" r="1" /><circle cx="7" cy="17.5" r="1" /></g></>,
  monitor: <><rect x="3" y="3" width="18" height="14" rx="1" /><path d="M8 21h8m-4-4v4" /></>,
  download: <path d="M12 3v12m-5-5 5 5 5-5M4 15v5h16v-5" />,
  chevron_right: <path d="m9 5 7 7-7 7" />,
  chevron_down: <path d="m5 9 7 7 7-7" />,
  chevron_up: <path d="m5 15 7-7 7 7" />,
  plus: <path d="M12 5v14M5 12h14" />,
  pin: <path d="M8 3h8l-1 8 3 3v2H6v-2l3-3zM12 16v6" transform="rotate(30 12 12)" />,
  close: <path d="m6 6 12 12M6 18 18 6" />,
  refresh: <><path d="M20 7v5h-5M4 17v-5h5" /><path d="M6.1 6.1A8 8 0 0 1 20 12M4 12a8 8 0 0 0 13.9 5.9" /></>,
  trash: <><path d="M3 6h18M9 6V3h6v3M5 6l1 15h12l1-15M10 10v7m4-7v7" /></>,
  unplug: <><path d="m16 3-4 4m9 1-4 4M3 21l4-4m-4-7 11 11M9 9l-3 3a4 4 0 0 0 6 6l3-3M3 3l18 18" /></>,
  plug: <path d="m16 3-4 4m9 1-4 4M3 21l5-5m0-8 8 8m-6-10 8 8-4 4a4 4 0 0 1-8-8z" />,
  folder: <path d="M3 7V4h6l3 3h9v13H3z" />,
  command: <path d="M9 9V6a3 3 0 1 0-3 3h12a3 3 0 1 0-3-3v12a3 3 0 1 0 3-3H6a3 3 0 1 0 3 3z" />,
  keyboard: <><rect x="2" y="5" width="20" height="14" rx="2" /><path d="M5.5 9h1m3 0h1m3 0h1m3 0h1M5.5 12h1m3 0h1m3 0h1m3 0h1M7 16h10" /></>,
  check: <path d="m5 12 4 4L19 6" />,
  arrow_left: <path d="M20 12H4m6-6-6 6 6 6" />,
  arrow_right: <path d="M4 12h16m-6-6 6 6-6 6" />,
  minus: <path d="M5 12h14" />,
  more: <g fill="currentColor" stroke="none"><circle cx="5" cy="12" r="1.8" /><circle cx="12" cy="12" r="1.8" /><circle cx="19" cy="12" r="1.8" /></g>,
  stop: <rect x="6" y="6" width="12" height="12" rx="1" />,
  copy: <><path d="M8 5V3h13v13h-3" /><rect x="3" y="8" width="13" height="13" rx="1" /></>,
  paste: <><path d="M8 5H5a1 1 0 0 0-1 1v14a1 1 0 0 0 1 1h14a1 1 0 0 0 1-1V6a1 1 0 0 0-1-1h-3" /><rect x="8" y="3" width="8" height="4" rx="1" /><path d="M8 12h8M8 16h6" /></>,
  select_all: <><rect x="3" y="3" width="18" height="18" rx="1" strokeDasharray="3 3" /><path d="M7 9h10M7 12h10M7 15h6" /></>,
  settings: <><path d="m9 3-1 3-3 1-2 4 2 2v4l4 2 3-1 3 1 4-2v-4l2-2-2-4-3-1-1-3z" /><circle cx="12" cy="11" r="3" /></>,
  search: <><circle cx="10" cy="10" r="6" /><path d="m15 15 6 6" /></>,
  locate: <><circle cx="12" cy="12" r="7" /><path d="M12 2v4m0 12v4M2 12h4m12 0h4" /><circle cx="12" cy="12" r="2" fill="currentColor" /></>,
  panel_left: <><rect x="3" y="3" width="18" height="18" rx="1" /><path d="M9 3v18" /></>,
  panes: <><rect x="3" y="4" width="18" height="16" rx="2" /><path d="M12 4v16m0-8h9" /></>,
  return_left: <path d="M9 4 3 10l6 6m-6-6h12a6 6 0 0 1 6 6v3" />,
  split_right: <><rect x="3" y="4" width="18" height="16" rx="2" /><path d="M12 4v16m2-8h5m-2.5-2.5v5" /></>,
  split_below: <><rect x="3" y="4" width="18" height="16" rx="2" /><path d="M3 12h18m-11.5 4h5M12 14v4" /></>,
  expand: <path d="M4 9V4h5m6 0h5v5m0 6v5h-5m-6 0H4v-5" />,
  collapse: <path d="M9 4v5H4m16 0h-5V4m0 16v-5h5M4 15h5v5" />,
} satisfies Record<string, ReactNode>;

export type IconName = keyof typeof paths;

interface Props {
  name: IconName;
  size?: number;
  class_name?: string;
}

/** Decorative icons inherit their accessible name from the containing control. */
export function Icon({ name, size = 16, class_name }: Props) {
  return (
    <svg
      className={class_name}
      width={size}
      height={size}
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.6"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
      focusable="false"
    >
      {paths[name]}
    </svg>
  );
}
