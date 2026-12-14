import { useId, useLayoutEffect, type RefObject } from "react";
import { useLocale } from "../../features/i18n/LocaleContext";
import type { SessionArchive } from "../../lib/types";
import { Icon } from "../ui/Icon";
import { SearchLabel } from "../ui/SearchLabel";
import { handleSessionFilterKeys, SessionFilter } from "./SessionFilter";

interface ArchiveRow {
  archive: SessionArchive;
  host: string;
  date: string;
}

interface Props {
  rows: readonly ArchiveRow[];
  total: number;
  query: string;
  disabled: boolean;
  selection: { archive: SessionArchive; index: number } | null;
  field: RefObject<HTMLInputElement | null>;
  list: RefObject<HTMLElement | null>;
  on_query(value: string): void;
  on_select(archive: SessionArchive, index?: number): void;
}

export function ArchiveList({ rows, total, query, disabled, selection, field, list, on_query, on_select }: Props) {
  const { t } = useLocale();
  const list_id = useId();
  useLayoutEffect(() => {
    if (list.current) list.current.scrollTop = 0;
  }, [list, query]);

  return <div className="archive-index" onKeyDown={(event) => {
    handleSessionFilterKeys(event, {
      field: field.current, list: list.current, row_selector: ".archive-card-select",
    });
  }}>
    <div className="archive-filter">
      <SessionFilter input_ref={field} list_id={list_id} label={t("archive.filter")} auto_focus
        query={query} on_query={on_query} disabled={disabled} />
      <span aria-live="polite" aria-atomic="true">
        {query ? t("workspace.session_count", { count: rows.length, total }) : total}
      </span>
    </div>
    <nav ref={list} id={list_id} aria-label={t("archive.retained")}>
      {rows.length === 0 && <p className="session-filter-empty">{t("archive.no_matches")}</p>}
      {rows.map(({ archive, host, date }) => {
        const active = selection?.archive === archive;
        const key = JSON.stringify([archive.host_key, archive.session_id]);
        return <section className={`session-row archive-card ${active ? "active" : ""}`} key={key}>
          <button className="session-select archive-card-select" type="button" aria-pressed={active}
            disabled={disabled} onClick={() => on_select(archive)}>
            <Icon name="terminal" class_name="session-icon" />
            <span className="session-copy">
              <strong title={archive.name}><SearchLabel text={archive.name} query={query} /></strong>
              <small title={host}><SearchLabel text={host} query={query} /></small>
              <small title={t("archive.archived_at", { date })}><SearchLabel text={date} query={query} /></small>
              {archive.terminals.length === 1 && <small title={archive.terminals[0].reason}>{archive.terminals[0].reason}</small>}
            </span>
          </button>
          {archive.terminals.length > 1 && <div className="archive-card-panes" aria-label={t("archive.panes", { name: archive.name })}>
            {archive.terminals.map((terminal, index) => <button key={terminal.terminal_id} type="button"
              aria-pressed={active && selection.index === index} disabled={disabled}
              onClick={() => on_select(archive, index)} title={terminal.reason}>
              {t("archive.pane_n", { index: index + 1 })}<span>{terminal.reason}</span>
            </button>)}
          </div>}
        </section>;
      })}
    </nav>
  </div>;
}
