import { useId, useLayoutEffect, useRef, useState, type KeyboardEvent, type ReactNode } from "react";
import { useLocale } from "../../features/i18n/LocaleContext";
import { Icon } from "../ui/Icon";
import "./SessionListFrame.css";

interface Props {
  actions: ReactNode;
  children: ReactNode;
  query: string;
  on_query(value: string): void;
}

/** Moving around a filtered list only changes focus. Session buttons own activation. */
export function SessionListFrame({ actions, children, query, on_query }: Props) {
  const { t } = useLocale();
  const list_id = useId();
  const list = useRef<HTMLDivElement>(null);
  const trigger = useRef<HTMLButtonElement>(null);
  const search = useRef<HTMLInputElement>(null);
  const [open, setOpen] = useState(false);
  const saved_scroll = useRef<number | null>(null);

  function change(value: string) {
    if (value.trim() && saved_scroll.current === null) saved_scroll.current = list.current?.scrollTop ?? 0;
    on_query(value);
  }

  useLayoutEffect(() => {
    if (!list.current || saved_scroll.current === null) return;
    list.current.scrollTop = query.trim() ? 0 : saved_scroll.current;
    if (!query.trim()) saved_scroll.current = null;
  }, [query]);

  function close() {
    setOpen(false);
    change("");
    trigger.current?.focus();
  }

  function handleKeys(event: KeyboardEvent<HTMLElement>) {
    if (!open || event.defaultPrevented || event.nativeEvent.isComposing ||
      event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return;
    const target = event.target;
    if (!(target instanceof HTMLElement) || !list.current) return;
    const in_field = target === search.current;
    if (!in_field && !target.matches(".session-select, .session-filter-clear")) return;
    if (event.key === "Escape") {
      event.preventDefault();
      event.stopPropagation();
      close();
      return;
    }
    if (event.key !== "ArrowDown" && event.key !== "ArrowUp") return;
    const rows = [...list.current.querySelectorAll<HTMLButtonElement>(".session-select:enabled")]
      .filter((row) => !row.closest("[hidden]"));
    const index = rows.findIndex((row) => row === target);
    const next = index + (event.key === "ArrowDown" ? 1 : -1);
    event.preventDefault();
    if (next < 0) search.current?.focus();
    else rows[next]?.focus();
  }

  const label = t("sidebar.search");
  return (
    <aside className="session-sidebar" aria-label={t("sidebar.sessions_panel")} onKeyDown={handleKeys}>
      <div className="sidebar-connections">
        <header className="sidebar-header">
          <strong>{t("sidebar.hosts")}</strong>
          <div className="sidebar-header-actions">
            <button
              ref={trigger}
              className="icon-button session-filter-trigger"
              type="button"
              aria-label={label}
              title={label}
              aria-expanded={open}
              onClick={() => open ? close() : setOpen(true)}
            >
              <Icon name="search" />
            </button>
            {actions}
          </div>
        </header>
        {open && (
          <div className="session-filter">
            <input
              autoFocus
              type="search"
              ref={search}
              data-local-shortcuts=""
              aria-label={t("sidebar.filter")}
              aria-controls={list_id}
              placeholder={t("sidebar.filter")}
              autoComplete="off"
              spellCheck={false}
              value={query}
              onChange={(event) => change(event.currentTarget.value)}
            />
            {query && (
              <button
                type="button"
                className="session-filter-clear icon-button"
                aria-label={t("sidebar.clear_filter")}
                title={t("sidebar.clear_filter")}
                onClick={() => {
                  change("");
                  search.current?.focus();
                }}
              >
                <Icon name="close" size={14} />
              </button>
            )}
          </div>
        )}
      </div>
      <div ref={list} id={list_id} className="session-list">{children}</div>
    </aside>
  );
}
