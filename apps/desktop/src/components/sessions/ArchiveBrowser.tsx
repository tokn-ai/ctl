import { useEffect, useId, useLayoutEffect, useMemo, useRef, useState } from "react";
import { useLocale } from "../../features/i18n/LocaleContext";
import { message, type DisplayText } from "../../features/i18n/messages";
import { targetKey, targetLabel } from "../../features/targets/targets";
import { localizedErrorText } from "../../lib/errors";
import { sessionArchive } from "../../lib/tauri";
import type { ConnectionTarget, SessionArchive } from "../../lib/types";
import { InlineFeedback } from "../feedback/InlineFeedback";
import { searchTerms } from "../../lib/searchTerms";
import { ArchiveList } from "./ArchiveList";
import { ArchivePane } from "./ArchivePane";
import "./archiveBrowser.css";

type Deletion = { pending: boolean; error?: DisplayText };

export function ArchiveBrowser({ targets, on_close }: {
  targets: readonly ConnectionTarget[];
  on_close(): void;
}) {
  const { t, locale, formatText } = useLocale();
  const [archives, setArchives] = useState<SessionArchive[] | null>(null);
  const [error, setError] = useState<DisplayText | null>(null);
  const [selection, setSelection] = useState<{ archive: SessionArchive; index: number } | null>(null);
  const [deletion, setDeletion] = useState<Deletion | null>(null);
  const pending = deletion?.pending;
  const [query, setQuery] = useState("");
  const field = useRef<HTMLInputElement>(null);
  const dated = useMemo(() => (archives ?? []).map((archive) => ({
    archive,
    date: new Date(archive.archived_at_ms).toLocaleString(locale),
  })), [archives, locale]);
  const index = useMemo(() => {
    const labels = new Map(targets.map((target) => [targetKey(target), targetLabel(target, locale)]));
    return dated.map(({ archive, date }) => ({ archive, date, host: labels.get(archive.host_key) ?? archive.host_key }));
  }, [dated, targets, locale]);
  const matches = searchTerms(query, locale);
  const rows = matches ? index.filter(({ archive, host, date }) => matches(archive.name, host, date)) : index;
  const selected = selection?.archive;
  const selected_index = selected ? rows.findIndex(({ archive }) => archive === selected) : -1;
  const current = rows[selected_index] ?? (pending && index.find(({ archive }) => archive === selected));
  const identity_id = useId();
  const warning_id = useId();
  const confirmation_details = `${identity_id} ${warning_id}`;
  const dialog = useRef<HTMLDialogElement>(null);
  const close = useRef<HTMLButtonElement>(null);
  const trigger = useRef<HTMLButtonElement>(null);
  const cancel = useRef<HTMLButtonElement>(null);
  const summary = useRef<HTMLDivElement>(null);
  const list = useRef<HTMLElement>(null);
  const restore = useRef<number | "trigger" | null>(null);

  useEffect(() => {
    dialog.current?.showModal();
    let cancelled = false;
    void sessionArchive({ kind: "list" }).then((response) => {
      if (cancelled) return;
      if (response.kind === "list") setArchives(response.archives);
      else setError(message("archive.unexpected"));
    }).catch((failure) => { if (!cancelled) setError(localizedErrorText(failure)); });
    return () => { cancelled = true; };
  }, []);

  useLayoutEffect(() => {
    if (deletion) (deletion.pending ? summary.current : cancel.current)?.focus();
    if (restore.current === "trigger") trigger.current?.focus();
    if (typeof restore.current === "number") {
      const cards = list.current?.querySelectorAll<HTMLButtonElement>(".archive-card-select");
      (cards?.[restore.current] ?? cards?.[restore.current - 1] ?? field.current ?? close.current)?.focus();
    }
    restore.current = null;
  }, [deletion]);

  // A filtered-out session must not retain a preview or an armed delete action.
  useLayoutEffect(() => {
    if (selected && selected_index === -1 && !pending) {
      setSelection(null);
      setDeletion(null);
    }
  }, [selected, selected_index, pending]);

  function select(archive: SessionArchive, index = 0) {
    setDeletion(null);
    setSelection({ archive, index });
  }

  function dismissConfirmation() {
    if (pending) return;
    restore.current = "trigger";
    setDeletion(null);
  }

  async function deleteSelected() {
    if (!archives || !selected || !deletion || pending) return;
    setDeletion({ pending: true });
    try {
      const { host_key, session_id } = selected;
      const response = await sessionArchive({ kind: "delete", host_key, session_id });
      if (response.kind !== "deleted") {
        setDeletion({ pending: false, error: message("archive.unexpected") });
        return;
      }
      restore.current = selected_index;
      setArchives(archives.filter((item) => item !== selected));
      setSelection(null);
      setDeletion(null);
    } catch (failure) {
      setDeletion({ pending: false, error: localizedErrorText(failure) });
    }
  }

  function dismissLayer() {
    if (deletion) dismissConfirmation();
    else if (query) {
      setQuery("");
      field.current?.focus();
    }
  }

  return <dialog ref={dialog} className="archive-browser" aria-label={t("archive.title")}
    closedby={pending ? "none" : "closerequest"} onClose={on_close}
    onKeyDown={(event) => {
      if (event.key !== "Escape" || (!deletion && !query) || event.nativeEvent.isComposing) return;
      event.preventDefault();
      dismissLayer();
    }}
    onCancel={(event) => {
      if (!deletion && !query) return;
      event.preventDefault();
      dismissLayer();
    }}>
    <header>
      <div><h2>{t("archive.title")}</h2><p>{t("archive.description")}</p></div>
      <button type="button" className="archive-action" ref={close} disabled={pending} onClick={on_close}>{t("archive.close")}</button>
    </header>
    {error && <InlineFeedback>{formatText(error)}</InlineFeedback>}
    {!archives && !error && <p role="status">{t("archive.loading")}</p>}
    {archives?.length === 0 && <p role="status">{t("archive.empty")}</p>}
    {!!archives?.length && <div className="archive-browser-content">
      <ArchiveList rows={rows} total={archives.length} field={field} list={list} query={query}
        disabled={!!pending} selection={selection} on_query={setQuery} on_select={select} />
      <div className="archive-preview">
        {selection && selected && current ? <>
          <div ref={summary} tabIndex={pending ? -1 : undefined}
            className={deletion ? "archive-confirm" : "archive-summary"} role={deletion ? "group" : undefined}
            aria-label={deletion ? t("archive.delete") : undefined}>
            <div id={identity_id} className="archive-identity">
              <strong>{selected.name}</strong>
              <span>
                {current.host} · <time>{current.date}</time>
                {" · "}<span className="archive-count">{t("archive.pane_count", { count: selected.terminals.length })}</span>
              </span>
            </div>
            {deletion ? <>
              <p id={warning_id}>{t("archive.delete_warning")}</p>
              {deletion.error && <InlineFeedback>{formatText(deletion.error)}</InlineFeedback>}
              <div className="archive-actions">
                <button ref={cancel} type="button" className="archive-action archive-cancel" disabled={pending}
                  aria-describedby={confirmation_details} onClick={dismissConfirmation}>{t("archive.cancel")}</button>
                <button type="button" className="archive-action archive-delete-confirm" disabled={pending}
                  aria-describedby={confirmation_details} onClick={deleteSelected}>
                  <span role="status">{t(pending ? "archive.deleting" : "archive.delete_confirm")}</span>
                </button>
              </div>
            </> : <button ref={trigger} type="button" className="archive-action archive-delete-trigger"
              onClick={() => setDeletion({ pending: false })}>{t("archive.delete")}</button>}
          </div>
          <ArchivePane key={JSON.stringify([selected.host_key, selected.session_id, selection.index])}
            archive={selected} pane={selected.terminals[selection.index]} deleting={!!pending} />
        </> : <pre className="archive-terminal archive-placeholder" aria-label={t("archive.terminal_output")}>{rows.length ? t("archive.select") : t("archive.adjust_filter")}</pre>}
      </div>
    </div>}
  </dialog>;
}
