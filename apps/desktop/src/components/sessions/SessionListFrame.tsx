import { useId, useLayoutEffect, useRef, useState, type ReactNode, type RefObject } from "react";
import { useLocale } from "../../features/i18n/LocaleContext";
import { Icon } from "../ui/Icon";
import { handleSessionFilterKeys, SessionFilter } from "./SessionFilter";
import "./SessionListFrame.css";

interface Props {
  actions: ReactNode;
  children: ReactNode;
  query: string;
  selected_key: string | null;
  active_row: RefObject<HTMLDivElement | null>;
  on_query(value: string): void;
}

/** Scroll just the list. A hidden viewport needs another attempt when shown. */
function revealRow(list: HTMLElement, row: HTMLElement | null) {
  if (!row) return true;
  const bounds = list.getBoundingClientRect();
  if (!bounds.height) return false;
  const { top, bottom, height } = row.getBoundingClientRect();
  const heading = row.closest(".session-group")?.firstElementChild;
  const inset = heading && heading !== row ? heading.getBoundingClientRect().height : 0;
  const start = bounds.top + (height + inset <= bounds.height ? inset : 0);
  if (top < start || height > bounds.height) {
    list.scrollTop += Math.floor(top - start);
  } else if (bottom > bounds.bottom) {
    list.scrollTop += Math.ceil(bottom - bounds.bottom);
  }
  return true;
}

export function SessionListFrame({ actions, children, query, selected_key, active_row, on_query }: Props) {
  const { t } = useLocale();
  const list_id = useId();
  const list = useRef<HTMLDivElement>(null);
  const trigger = useRef<HTMLButtonElement>(null);
  const search = useRef<HTMLInputElement>(null);
  const [open, setOpen] = useState(false);
  const saved_scroll = useRef<{ top: number; key: string | null } | null>(null);
  const pending_reveal = useRef(false);
  const previous = useRef<{ row: HTMLElement | null; key: string | null; query: string } | null>(null);

  function change(value: string) {
    if (value.trim() && !saved_scroll.current) {
      saved_scroll.current = { top: list.current?.scrollTop ?? 0, key: selected_key };
    }
    on_query(value);
  }

  // A row can appear after selection, or be replaced by a collapsed host.
  // Avoid measuring the list on ordinary clock, status and output updates.
  useLayoutEffect(() => {
    const viewport = list.current!;
    const row = active_row.current;
    const last = previous.current;
    previous.current = { row, key: selected_key, query };
    if (last?.query !== query) pending_reveal.current = false;
    if (saved_scroll.current && !query.trim()) {
      const saved = saved_scroll.current;
      saved_scroll.current = null;
      if (saved.key === selected_key) viewport.scrollTop = saved.top;
      else pending_reveal.current = !revealRow(viewport, row);
    } else if (query.trim() && last?.query !== query) {
      viewport.scrollTop = 0;
    } else if (last?.key !== selected_key || last?.row !== row) {
      pending_reveal.current = !revealRow(viewport, row);
    }
  });

  useLayoutEffect(() => {
    if (typeof ResizeObserver === "undefined") return;
    const viewport = list.current!;
    let visible = viewport.getBoundingClientRect().height > 0;
    const observer = new ResizeObserver(() => {
      const was_visible = visible;
      visible = viewport.getBoundingClientRect().height > 0;
      if (visible && (pending_reveal.current || (!was_visible && !saved_scroll.current))) {
        pending_reveal.current = !revealRow(viewport, active_row.current);
      }
    });
    observer.observe(viewport);
    return () => observer.disconnect();
  }, [active_row]);

  function close() {
    setOpen(false);
    change("");
    trigger.current?.focus();
  }

  const label = t("sidebar.search");
  return (
    <aside className="session-sidebar" aria-label={t("sidebar.sessions_panel")} onKeyDown={(event) => handleSessionFilterKeys(event, {
      field: search.current, list: list.current, row_selector: ".session-select", prevent_scroll: true, dismiss: close,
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
          <SessionFilter input_ref={search} list_id={list_id} label={t("sidebar.filter")}
            auto_focus query={query} on_query={change} />
        )}
      </div>
      <div
        ref={list}
        id={list_id}
        className="session-list"
        onFocus={(event) => {
          if (event.target.matches(":focus-visible")) {
            revealRow(event.currentTarget, event.target.closest(".session-row"));
          }
        }}
      >
        {children}
      </div>
    </aside>
  );
}
