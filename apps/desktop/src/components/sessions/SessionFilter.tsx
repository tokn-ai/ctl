import type { KeyboardEvent, RefObject } from "react";
import { useLocale } from "../../features/i18n/LocaleContext";
import { navigableRows, pageRow } from "./sessionListNavigation";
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
  prevent_scroll?: boolean;
  focus_search?(key: string): void;
  dismiss?(): void;
}

/** Rows can be browsed independently of the search field. Let the controls
 * handle activation and leave Home and End to text editing inside the field. */
export function handleSessionFilterKeys(event: KeyboardEvent<HTMLElement>, {
  field, list, row_selector, prevent_scroll, focus_search, dismiss,
}: Navigation) {
  if (!list || event.defaultPrevented || event.nativeEvent.isComposing ||
    event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return;
  const target = event.target;
  if (!(target instanceof HTMLElement)) return;
  if (event.key === "/" && focus_search && target.dataset.searchKey && list.contains(target)) {
    event.preventDefault();
    event.stopPropagation();
    focus_search(target.dataset.searchKey);
    return;
  }
  const row = list.contains(target) && target.matches(row_selector);
  if (!row && target !== field && !target.matches(".session-filter-clear")) return;
  if (event.key === "Escape" && field && dismiss) {
    event.preventDefault();
    event.stopPropagation();
    dismiss();
    return;
  }
  if (row && (event.key === "PageUp" || event.key === "PageDown")) {
    event.preventDefault();
    event.stopPropagation();
    pageRow(list, navigableRows(list, row_selector, target), target, event.key)?.focus({ preventScroll: prevent_scroll });
    return;
  }
  const boundary = row && (event.key === "Home" || event.key === "End");
  if (!boundary && event.key !== "ArrowDown" && event.key !== "ArrowUp") return;
  event.preventDefault();
  const rows = navigableRows(list, row_selector, row && !boundary ? target : undefined);
  if (boundary) {
    rows[event.key === "Home" ? 0 : rows.length - 1]?.focus({ preventScroll: prevent_scroll });
    return;
  }
  const next = rows.indexOf(target) + (event.key === "ArrowDown" ? 1 : -1);
  if (next < 0) field?.focus();
  else rows[next]?.focus({ preventScroll: prevent_scroll });
}
