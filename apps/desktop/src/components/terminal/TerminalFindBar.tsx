import { useLayoutEffect, useRef, useState, type RefObject } from "react";
import { useLocale } from "../../features/i18n/LocaleContext";
import { COMMAND_IDS } from "../../features/commands/commandIds";
import type { TerminalFindQuery, TerminalFindStatus } from "../../features/terminal/terminalFind";
import { Icon } from "../ui/Icon";
import { TerminalFindMap } from "./TerminalFindMap";
import "./TerminalFindBar.css";

interface TerminalFindBarProps {
  focus_on_mount?: boolean;
  query: Required<TerminalFindQuery>;
  result: TerminalFindStatus;
  on_query_change(query: Required<TerminalFindQuery>): void;
  on_previous(): void;
  on_next(): void;
  on_jump(position: number): void;
  on_seek(position: number): void;
  on_close(): void;
}

export function TerminalFindBar({
  query, result, on_query_change, on_previous, on_next, on_jump, on_seek, on_close, focus_on_mount = true,
}: TerminalFindBarProps) {
  const { t } = useLocale();
  const input = useRef<HTMLInputElement>(null);
  useLayoutEffect(() => {
    if (!focus_on_mount) return;
    input.current?.focus({ preventScroll: true });
    input.current?.select();
  }, [focus_on_mount]);
  const { term } = query;
  const { total, current, searching } = result;
  const label = t("terminal.find_label");
  const previous_label = t("terminal.find_previous");
  const next_label = t("terminal.find_next");
  const close_label = t("terminal.find_close");
  const can_navigate = term.length > 0 && !searching && total > 0;
  const has_position = can_navigate && current > 0;
  let status = "";
  if (term.length > 0) {
    if (searching) status = t("terminal.find_searching");
    else if (!total) status = t("terminal.find_no_matches");
    else if (current > 0) status = t("terminal.find_result_count", { current, total });
    else status = t("terminal.find_total_matches", { total });
  }

  function option(key: "case_sensitive" | "whole_word", label: string) {
    return <button
      className="terminal-find-option"
      type="button"
      aria-label={label}
      title={label}
      aria-pressed={query[key]}
      onClick={(event) => {
        on_query_change({ ...query, [key]: !query[key] });
        if (event.detail > 0) input.current?.focus({ preventScroll: true });
      }}
    >{key === "case_sensitive" ? "Aa" : <span className="terminal-find-word">ab</span>}</button>;
  }

  return (
    <div
      className="terminal-find-bar"
      role="search"
      aria-label={label}
      onKeyDown={(event) => {
        const key = event.nativeEvent;
        if (event.defaultPrevented || key.isComposing || key.keyCode === 229) return;
        if (event.key === "Escape") {
          event.preventDefault();
          event.stopPropagation();
          on_close();
        } else if (event.key === "Enter" && event.target instanceof HTMLInputElement &&
          !event.altKey && !event.ctrlKey && !event.metaKey) {
          event.preventDefault();
          event.stopPropagation();
          if (can_navigate) {
            if (event.shiftKey) on_previous();
            else on_next();
          }
        }
      }}
    >
      <div className="terminal-find-field">
        <Icon name="search" size={14} />
        <input
          ref={input}
          data-local-shortcuts={COMMAND_IDS.latestOutput}
          type="search"
          aria-label={label}
          placeholder={label}
          value={term}
          onChange={(event) => on_query_change({ ...query, term: event.currentTarget.value })}
          autoComplete="off"
          autoCapitalize="off"
          autoCorrect="off"
          spellCheck={false}
        />
        {option("case_sensitive", t("terminal.find_match_case"))}
        {option("whole_word", t("terminal.find_match_word"))}
      </div>
      <div className="terminal-find-controls">
        <span className="terminal-find-result" title={status || undefined}>
          <span role="status" aria-atomic="true" className={has_position ? "terminal-find-announcement" : undefined}>{status}</span>
          {has_position && <FindPosition current={current} total={total} status={status} input={input} on_jump={on_jump} />}
        </span>
        <button type="button" aria-label={previous_label} title={previous_label} aria-keyshortcuts="Shift+Enter" disabled={!can_navigate} onClick={on_previous}>
          <Icon name="chevron_down" size={14} class_name="terminal-find-up" />
        </button>
        <button type="button" aria-label={next_label} title={next_label} aria-keyshortcuts="Enter" disabled={!can_navigate} onClick={on_next}>
          <Icon name="chevron_down" size={14} />
        </button>
        <button type="button" aria-label={close_label} title={close_label} aria-keyshortcuts="Escape" onClick={on_close}>
          <Icon name="close" size={14} />
        </button>
      </div>
      {can_navigate && result.map && (
        <TerminalFindMap
          map={result.map} current={current} total={total} status={status}
          on_previous={on_previous} on_next={on_next} on_seek={on_seek}
          input={input}
        />
      )}
    </div>
  );
}

function FindPosition({ current, total, status, input, on_jump }: {
  current: number;
  total: number;
  status: string;
  input: RefObject<HTMLInputElement | null>;
  on_jump(position: number): void;
}) {
  const { t } = useLocale();
  const [value, setValue] = useState<string | null>(null);
  const root = useRef<HTMLSpanElement>(null);
  useLayoutEffect(() => {
    const counter = root.current;
    return () => {
      if (counter?.contains(document.activeElement)) input.current?.focus({ preventScroll: true });
    };
  }, [input]);
  const label = t("terminal.find_go_to");
  const hint = t("terminal.find_match_range", { total });
  const valid = value !== null && /^[0-9]+$/.test(value) && Number(value) >= 1 && Number(value) <= total;
  return (
    <span ref={root} className="terminal-find-position" dir="ltr">
      {value === null ? (
        <button type="button" aria-label={label} aria-description={status} title={`${label}\n${status}`}
          onClick={() => setValue(String(current))}>
          <span aria-hidden="true">{current}/{total}</span>
        </button>
      ) : (
        <>
          <input type="text" inputMode="numeric" data-local-shortcuts="" autoComplete="off" autoFocus
            aria-label={t("terminal.find_match_number")} aria-description={hint} title={hint}
            aria-invalid={value !== "" && !valid} value={value} style={{ width: `${String(total).length + 1}ch` }}
            onFocus={(event) => event.currentTarget.select()}
            onBlur={() => setValue(null)}
            onChange={(event) => setValue(event.currentTarget.value)}
            onKeyDown={(event) => {
              if (event.nativeEvent.isComposing || event.nativeEvent.keyCode === 229) return;
              if (event.key !== "Enter" && event.key !== "Escape") return;
              event.preventDefault();
              event.stopPropagation();
              if (event.key === "Enter") {
                if (!valid) return;
                on_jump(Number(value));
              }
              input.current?.focus({ preventScroll: true });
            }}
          />
          <span aria-hidden="true">/{total}</span>
        </>
      )}
    </span>
  );
}
