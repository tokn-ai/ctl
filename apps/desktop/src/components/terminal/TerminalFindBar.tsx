import { useLocale } from "../../features/i18n/LocaleContext";
import { COMMAND_IDS } from "../../features/commands/commandIds";
import { Icon } from "../ui/Icon";
import "./TerminalFindBar.css";

interface TerminalFindBarProps {
  term: string;
  result: { total: number; current: number; searching: boolean };
  on_term_change(term: string): void;
  on_previous(): void;
  on_next(): void;
  on_close(): void;
}

export function TerminalFindBar({
  term, result, on_term_change, on_previous, on_next, on_close,
}: TerminalFindBarProps) {
  const { t } = useLocale();
  const { total, current, searching } = result;
  const label = t("terminal.find_label");
  const previous_label = t("terminal.find_previous");
  const next_label = t("terminal.find_next");
  const close_label = t("terminal.find_close");
  const can_navigate = term.length > 0 && !searching && total > 0;
  let status = "";
  if (term.length > 0) {
    if (searching) status = t("terminal.find_searching");
    else if (!total) status = t("terminal.find_no_matches");
    else if (current > 0) status = t("terminal.find_result_count", { current, total });
    else status = t("terminal.find_total_matches", { total });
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
          data-local-shortcuts={COMMAND_IDS.latestOutput}
          type="search"
          aria-label={label}
          placeholder={label}
          value={term}
          onChange={(event) => on_term_change(event.currentTarget.value)}
          autoFocus
          autoComplete="off"
          autoCapitalize="off"
          autoCorrect="off"
          spellCheck={false}
        />
      </div>
      <div className="terminal-find-controls">
        <span className="terminal-find-result" role="status" aria-atomic="true" title={status || undefined}>{status}</span>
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
    </div>
  );
}
