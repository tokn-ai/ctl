import type { KeyboardEvent, RefObject } from "react";
import { useLocale } from "../../features/i18n/LocaleContext";
import { Icon } from "../ui/Icon";
import "./SessionFilter.css";

interface Props {
  input_ref: RefObject<HTMLInputElement | null>;
  list_id: string;
  label: string;
  query: string;
  disabled?: boolean;
  auto_focus?: boolean;
  on_query(value: string): void;
}

export function SessionFilter({ input_ref, list_id, label, query, auto_focus, disabled, on_query }: Props) {
  const { t } = useLocale();
  return (
    <div className="session-filter">
      <input
        autoFocus={auto_focus}
        disabled={disabled}
        type="search"
        ref={input_ref}
        data-local-shortcuts=""
        aria-label={label}
        aria-controls={list_id}
        placeholder={label}
        autoComplete="off"
        spellCheck={false}
        value={query}
        onChange={(event) => on_query(event.currentTarget.value)}
      />
      {query && (
        <button
          type="button"
          className="session-filter-clear icon-button"
          disabled={disabled}
          aria-label={t("sidebar.clear_filter")}
          title={t("sidebar.clear_filter")}
          onClick={() => {
            on_query("");
            input_ref.current?.focus();
          }}
        >
          <Icon name="close" size={14} />
        </button>
      )}
    </div>
  );
}

interface Navigation {
  field: HTMLInputElement | null;
  list: HTMLElement | null;
  row_selector: string;
  allow_without_filter?: boolean;
  prevent_scroll?: boolean;
  dismiss?(): void;
}

/** Only move focus. The session buttons own activation, including Enter and Space. */
export function handleSessionFilterKeys(event: KeyboardEvent<HTMLElement>, {
  field, list, row_selector, allow_without_filter, prevent_scroll, dismiss,
}: Navigation) {
  if ((!field && !allow_without_filter) || !list || event.defaultPrevented || event.nativeEvent.isComposing ||
    event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return;
  const target = event.target;
  if (!(target instanceof HTMLElement)) return;
  if (target !== field && !target.matches(".session-filter-clear") &&
    !(list.contains(target) && target.matches(row_selector))) return;
  if (event.key === "Escape" && dismiss) {
    event.preventDefault();
    event.stopPropagation();
    dismiss();
    return;
  }
  if (event.key !== "ArrowDown" && event.key !== "ArrowUp") return;
  const rows = [...list.querySelectorAll<HTMLElement>(row_selector)]
    .filter((row) => row.matches(":enabled") && !row.closest("[hidden]"));
  const index = rows.findIndex((row) => row === target);
  const next = index + (event.key === "ArrowDown" ? 1 : -1);
  event.preventDefault();
  if (next < 0) field?.focus();
  else rows[next]?.focus({ preventScroll: prevent_scroll });
}
