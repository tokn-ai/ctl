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
  reveal?: { clear_filter: boolean; expand(): void };
  active_row: RefObject<HTMLDivElement | null>;
  on_query(value: string): void;
}

export function SessionListFrame({ actions, children, query, selected_key, active_row, on_query, compact, on_compact, reveal }: Props) {
  const { t } = useLocale();
  const list_id = useId();
  const { list, rememberVisibleRow, rememberScroll, revealControl } = useSessionListScroll({
    selected_key, active_row, query, compact,
  });
  const trigger = useRef<HTMLButtonElement>(null);
  const search = useRef<HTMLInputElement>(null);
  const search_origin = useRef<{ key: string; selected: string | null } | null>(null);
  const [focus_request, requestFocus] = useState<{ kind: "origin"; key: string } | { kind: "active" } | null>(null);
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

  // Search and disclosure can replace the target. Focus once, after React
  // has restored the rows and the list's previous scroll position.
  useLayoutEffect(() => {
    if (!focus_request) return;
    const target = focus_request.kind === "active"
      ? active_row.current?.querySelector<HTMLElement>(".session-select")
      : Array.from(list.current!.querySelectorAll<HTMLElement>("[data-search-key]"))
        .find((node) => node.dataset.searchKey === focus_request.key);
    if (!target || target.matches(':disabled, [aria-disabled="true"]') || target.closest("[hidden]")) {
      trigger.current?.focus();
      return;
    }
    revealControl(target);
    target.focus({ preventScroll: true });
  }, [focus_request, active_row, list, revealControl]);

  function close() {
    const origin = search_origin.current;
    search_origin.current = null;
    setOpen(false);
    change("");
    if (origin?.selected === selected_key) requestFocus({ kind: "origin", key: origin.key });
    else trigger.current?.focus();
  }

  const label = t("sidebar.search");
  const reveal_label = t(reveal?.clear_filter ? "sidebar.reveal_filtered" : "sidebar.reveal");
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
              type="button"
              className="icon-button session-reveal-active"
              aria-label={reveal_label}
              title={reveal_label}
              aria-controls={list_id}
              disabled={!reveal}
              onClick={() => {
                search_origin.current = null;
                if (reveal?.clear_filter) {
                  setOpen(false);
                  change("");
                }
                reveal?.expand();
                requestFocus({ kind: "active" });
              }}
            >
              <Icon name="locate" />
            </button>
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
