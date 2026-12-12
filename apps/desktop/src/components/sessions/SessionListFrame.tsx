import { useId, useLayoutEffect, useRef, useState, type ReactNode, type RefObject } from "react";
import { useLocale } from "../../features/i18n/LocaleContext";
import { Icon } from "../ui/Icon";
import { handleSessionFilterKeys, SessionFilter } from "./SessionFilter";
import { useSessionListScroll } from "./useSessionListScroll";
import "./SessionListFrame.css";

interface Props {
  actions: ReactNode;
  children: ReactNode;
  query: string;
  compact: boolean;
  on_compact(value: boolean): void;
  selected_key: string | null;
  active_row: RefObject<HTMLDivElement | null>;
  on_query(value: string): void;
}

export function SessionListFrame({ actions, children, query, selected_key, active_row, on_query, compact, on_compact }: Props) {
  const { t } = useLocale();
  const list_id = useId();
  const { list, rememberVisibleRow, rememberScroll, revealControl } = useSessionListScroll({
    selected_key, active_row, query, compact,
  });
  const trigger = useRef<HTMLButtonElement>(null);
  const search = useRef<HTMLInputElement>(null);
  const search_origin = useRef<{ key: string; selected: string | null } | null>(null);
  const [open, setOpen] = useState(false);
  const filtering = !!query.trim();

  function change(value: string) {
    rememberScroll(value);
    on_query(value);
  }

  function beginSearch(key: string) {
    if (open) {
      search.current?.focus();
      return;
    }
    search_origin.current = { key, selected: selected_key };
    setOpen(true);
  }

  // Filtering can remove the original button. Look up its stable key only
  // after the unfiltered rows and the saved scroll offset have returned.
  useLayoutEffect(() => {
    const origin = search_origin.current;
    if (open || !origin) return;
    search_origin.current = null;
    const viewport = list.current!;
    const target = origin.selected === selected_key && Array.from(viewport.querySelectorAll<HTMLElement>("[data-search-key]"))
      .find((node) => node.dataset.searchKey === origin.key);
    if (!target || target.matches(":disabled") || target.closest("[hidden]")) {
      trigger.current?.focus();
      return;
    }
    revealControl(target);
    target.focus({ preventScroll: true });
  }, [open, selected_key, list, revealControl]);

  function close() {
    setOpen(false);
    change("");
    if (!search_origin.current) trigger.current?.focus();
  }

  const label = t("sidebar.search");
  return (
    <aside className="session-sidebar" aria-label={t("sidebar.sessions_panel")} onKeyDown={(event) => handleSessionFilterKeys(event, {
      field: search.current, list: list.current, row_selector: ".session-select", prevent_scroll: true,
      focus_search: beginSearch, dismiss: close,
    })}>
      <div className="sidebar-connections">
        <header className="sidebar-header">
          <strong>{t("sidebar.hosts")}</strong>
          <div className="sidebar-header-actions">
            <button
              ref={trigger}
              className="icon-button session-filter-trigger"
              type="button"
              aria-label={label}
              aria-keyshortcuts="/"
              title={t("tabs.switcher_shortcut", { title: label, shortcut: "/" })}
              aria-expanded={open}
              onClick={() => {
                search_origin.current = null;
                if (open) close();
                else setOpen(true);
              }}
            >
              <Icon name="search" />
            </button>
            <button
              type="button"
              className="icon-button session-density-toggle"
              aria-label={t("sidebar.compact")}
              aria-pressed={compact}
              aria-controls={list_id}
              disabled={filtering}
              title={t(filtering ? "sidebar.compact_filter" : "sidebar.compact")}
              onClick={() => {
                rememberVisibleRow();
                on_compact(!compact);
              }}
            >
              <Icon name="compact_rows" />
            </button>
            {actions}
          </div>
        </header>
        {open && (
          <SessionFilter input_ref={search} list_id={list_id} label={t("sidebar.filter")}
            auto_focus query={query} on_query={change} />
        )}
      </div>
      <div
        ref={list}
        id={list_id}
        className="session-list"
        onFocus={(event) => {
          if (event.target.matches(":focus-visible")) revealControl(event.target);
        }}
      >
        {children}
      </div>
    </aside>
  );
}
