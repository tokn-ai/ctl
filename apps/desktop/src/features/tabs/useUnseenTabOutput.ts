import { useCallback, useLayoutEffect, useRef, useState } from "react";

export function useUnseenTabOutput(open_keys: ReadonlySet<string>, visible_key: string | null) {
  const [unseen_output_keys, setUnseenOutputKeys] = useState<ReadonlySet<string>>(() => new Set());
  const unseen = useRef(unseen_output_keys);
  const view = useRef({ open_keys, visible_key });

  useLayoutEffect(() => {
    view.current = { open_keys, visible_key };
    const current = unseen.current;
    if (!current.size) return;
    const retained = new Set([...current].filter((key) => key !== visible_key && open_keys.has(key)));
    if (retained.size === current.size) return;
    unseen.current = retained;
    setUnseenOutputKeys(retained);
  }, [open_keys, visible_key]);

  const markUnseenOutput = useCallback((key: string) => {
    const { open_keys, visible_key } = view.current;
    // Output can arrive faster than React commits. Later frames only need a set lookup.
    if (key === visible_key || !open_keys.has(key) || unseen.current.has(key)) return;
    const next = new Set(unseen.current).add(key);
    unseen.current = next;
    setUnseenOutputKeys(next);
  }, []);

  return { unseen_output_keys, markUnseenOutput };
}
