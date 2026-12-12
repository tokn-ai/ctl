import { useEffect, useId, useLayoutEffect, useRef, useState } from "react";
import { useLocale } from "../../features/i18n/LocaleContext";
import { message, type DisplayText } from "../../features/i18n/messages";
import { targetKey, targetLabel } from "../../features/targets/targets";
import { localizedErrorText } from "../../lib/errors";
import { sessionArchive } from "../../lib/tauri";
import type { ConnectionTarget, SessionArchive } from "../../lib/types";
import { InlineFeedback } from "../feedback/InlineFeedback";
import { Icon } from "../ui/Icon";
import { ArchivePane } from "./ArchivePane";
import "./archiveBrowser.css";

type Deletion = { pending: boolean; error?: DisplayText };

function archiveKey({ host_key, session_id }: SessionArchive) {
  return JSON.stringify([host_key, session_id]);
}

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
  const selected = selection?.archive;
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
      (cards?.[restore.current] ?? cards?.[restore.current - 1] ?? close.current)?.focus();
    }
    restore.current = null;
  }, [deletion]);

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
      restore.current = archives.indexOf(selected);
      setArchives(archives.filter((item) => item !== selected));
      setSelection(null);
      setDeletion(null);
    } catch (failure) {
      setDeletion({ pending: false, error: localizedErrorText(failure) });
    }
  }

  function hostLabel(archive: SessionArchive) {
    const target = targets.find((candidate) => targetKey(candidate) === archive.host_key);
    return target ? targetLabel(target, locale) : archive.host_key;
  }

  return <dialog ref={dialog} className="archive-browser" aria-label={t("archive.title")}
    closedby={pending ? "none" : "closerequest"} onClose={on_close}
    onKeyDown={(event) => {
      if (event.key !== "Escape" || !deletion || event.nativeEvent.isComposing) return;
      event.preventDefault();
      dismissConfirmation();
    }}
    onCancel={(event) => {
      if (!deletion) return;
      event.preventDefault();
      dismissConfirmation();
    }}>
    <header>
      <div><h2>{t("archive.title")}</h2><p>{t("archive.description")}</p></div>
      <button type="button" className="archive-action" ref={close} disabled={pending} onClick={on_close}>{t("archive.close")}</button>
    </header>
    {error && <InlineFeedback>{formatText(error)}</InlineFeedback>}
    {!archives && !error && <p role="status">{t("archive.loading")}</p>}
    {archives?.length === 0 && <p role="status">{t("archive.empty")}</p>}
    {!!archives?.length && <div className="archive-browser-content">
      <nav ref={list} aria-label={t("archive.retained")}>{archives.map((archive) => {
        const active = selected === archive;
        const host = hostLabel(archive);
        const date = new Date(archive.archived_at_ms).toLocaleString(locale);
        return <section className={`session-row archive-card ${active ? "active" : ""}`} key={archiveKey(archive)}>
          <button className="session-select archive-card-select" type="button" aria-pressed={active}
            disabled={pending} onClick={() => select(archive)}>
            <Icon name="terminal" class_name="session-icon" />
            <span className="session-copy">
              <strong title={archive.name}>{archive.name}</strong>
              <small title={host}>{host}</small>
              <small title={t("archive.archived_at", { date })}>{date}</small>
              {archive.terminals.length === 1 && <small title={archive.terminals[0].reason}>{archive.terminals[0].reason}</small>}
            </span>
          </button>
          {archive.terminals.length > 1 && <div className="archive-card-panes" aria-label={t("archive.panes", { name: archive.name })}>
            {archive.terminals.map((terminal, index) => <button key={terminal.terminal_id} type="button"
              aria-pressed={active && selection?.index === index} disabled={pending}
              onClick={() => select(archive, index)} title={terminal.reason}>
              {t("archive.pane_n", { index: index + 1 })}<span>{terminal.reason}</span>
            </button>)}
          </div>}
        </section>;
      })}</nav>
      <div className="archive-preview">
        {selection && selected ? <>
          <div ref={summary} tabIndex={pending ? -1 : undefined}
            className={deletion ? "archive-confirm" : "archive-summary"} role={deletion ? "group" : undefined}
            aria-label={deletion ? t("archive.delete") : undefined}>
            <div id={identity_id} className="archive-identity">
              <strong>{selected.name}</strong>
              <span>
                {hostLabel(selected)} · <time>{new Date(selected.archived_at_ms).toLocaleString(locale)}</time>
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
          <ArchivePane key={JSON.stringify([archiveKey(selected), selection.index])}
            archive={selected} pane={selected.terminals[selection.index]} deleting={!!pending} />
        </> : <pre className="archive-terminal archive-placeholder" aria-label={t("archive.terminal_output")}>{t("archive.select")}</pre>}
      </div>
    </div>}
  </dialog>;
}
