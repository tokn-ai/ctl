import type { ReactNode } from "react";
import type { MenuAction } from "../ui/ActionMenu";
import { Icon } from "../ui/Icon";

export interface SessionTabProps {
  tab_open: boolean;
  close_shortcut?: MenuAction["shortcut"];
  pin_status?: string;
  pin_action?: MenuAction;
}

export function SessionTabMarkers({ pinned, unseen, progress }: { pinned: boolean; unseen?: boolean; progress?: ReactNode }) {
  if (!pinned && !unseen && !progress) return null;
  return (
    <span className="session-tab-markers" aria-hidden="true">
      {pinned && <Icon name="pin" size={14} class_name="session-pin" />}
      {progress ?? (unseen && <span className="session-unseen" />)}
    </span>
  );
}
