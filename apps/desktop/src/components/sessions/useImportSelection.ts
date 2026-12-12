import { useLayoutEffect, useRef, useState } from "react";
import { sessionKey } from "../../features/targets/targets";
import type { SessionImport } from "../../features/workspace/sessionImport";
import { searchTerms } from "../../lib/searchTerms";
import { displayWorkingDirectory } from "../../lib/shellState";

export function useImportSelection(available: SessionImport[], submitted: SessionImport[] | undefined, locale: string) {
  const [checked, setChecked] = useState<ReadonlySet<string>>(new Set());
  const [filter, setFilter] = useState("");
  const [review, setReview] = useState(false);
  const field = useRef<HTMLInputElement>(null);
  const list = useRef<HTMLDivElement>(null);
  const focus_index = useRef<number | null>(null);

  // Always derive the batch in discovery order. A workspace refresh may have
  // added some of these sessions while the picker was open.
  const entries = submitted ?? available.filter(({ session }) => checked.has(sessionKey(session)));
  if (!submitted && entries.length !== checked.size) {
    setChecked(new Set(entries.map(({ session }) => sessionKey(session))));
    if (!entries.length) setReview(false);
  }
  const reviewing = review && !submitted && entries.length > 0;
  const query = reviewing || submitted ? "" : filter;
  const matches = searchTerms(query, locale);
  const rows = (reviewing || submitted ? entries : available).flatMap(({ session, shell_state }) => {
    const directory = shell_state && displayWorkingDirectory(shell_state);
    return !matches || matches(session.name, directory, session.session_id)
      ? [{ session, key: sessionKey(session), directory }] : [];
  });
  const selected = rows.filter(({ key }) => checked.has(key)).length;
  const all_selected = rows.length > 0 && selected === rows.length;

  useLayoutEffect(() => {
    if (list.current) list.current.scrollTop = 0;
  }, [filter, reviewing, submitted]);

  // Removing a checked row during review unmounts its focused checkbox.
  // Stay at its position, or move to the previous row when removing the last.
  useLayoutEffect(() => {
    const index = focus_index.current;
    focus_index.current = null;
    if (submitted || (index === null && document.activeElement !== document.body)) return;
    if (reviewing) {
      const boxes = list.current?.querySelectorAll<HTMLInputElement>('input[type="checkbox"]');
      (boxes?.[index ?? 0] ?? boxes?.[boxes.length - 1])?.focus();
    } else {
      field.current?.focus();
    }
  }, [reviewing, checked, available, submitted]);

  function toggleReview() {
    if (submitted || !entries.length) return;
    if (!reviewing) focus_index.current = 0;
    setReview(!reviewing);
  }

  function toggle(key: string) {
    if (submitted) return;
    if (reviewing) {
      if (rows.length === 1) setReview(false);
      else focus_index.current = rows.findIndex((row) => row.key === key);
    }
    const next = new Set(checked);
    if (next.has(key)) next.delete(key);
    else next.add(key);
    setChecked(next);
  }

  function toggleVisible() {
    if (reviewing || submitted) return;
    const next = new Set(checked);
    for (const { key } of rows) {
      if (all_selected) next.delete(key);
      else next.add(key);
    }
    setChecked(next);
  }

  return {
    rows, entries, checked, field, list, query, setFilter, reviewing,
    filtered: !!matches, all_selected, hidden: entries.length - selected,
    toggle, toggleVisible, toggleReview,
  };
}
