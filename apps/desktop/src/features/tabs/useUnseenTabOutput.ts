import { useCallback, useLayoutEffect, useRef, useState } from "react";
import type { PaneUpdate } from "../terminal/TabActivityContext";

const primary = Symbol("primary");

export function useUnseenTabOutput(open_keys: ReadonlySet<string>, visible_key: string | null) {
  const [unseen_output_keys, setUnseenOutputKeys] = useState<ReadonlySet<string>>(() => new Set());
  // A new turn can clear its own unread marker without consuming a sibling's.
  const panes = useRef(new Map<string, Set<symbol>>());
  const view = useRef({ open_keys, visible_key });

  useLayoutEffect(() => {
    view.current = { open_keys, visible_key };
    const current = panes.current;
    const before = current.size;
    for (const key of current.keys()) {
      if (key === visible_key || !open_keys.has(key)) current.delete(key);
    }
    if (current.size !== before) setUnseenOutputKeys(new Set(current.keys()));
  }, [open_keys, visible_key]);

  const markUnseenOutput = useCallback((key: string, update?: PaneUpdate) => {
    const { open_keys, visible_key } = view.current;
    if (key === visible_key || !open_keys.has(key) || (update && update.unread === undefined)) return;
    const current = panes.current;
    const group = current.get(key);
    const pane = update?.pane ?? primary;
    if (update?.unread === false) {
      if (!group?.delete(pane) || group.size) return;
      current.delete(key);
    } else if (group) {
      group.add(pane);
      return;
    } else {
      current.set(key, new Set([pane]));
    }
    setUnseenOutputKeys(new Set(current.keys()));
  }, []);

  return { unseen_output_keys, markUnseenOutput };
}
