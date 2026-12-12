import { useId, useLayoutEffect, useMemo, useRef, useState } from "react";
import { useCommandScope } from "../../features/commands/CommandContext";
import { QUICK_INPUT_IDS } from "../../features/commands/commandIds";
import { useLocale } from "../../features/i18n/LocaleContext";
import { message, type DisplayText } from "../../features/i18n/messages";
import { sessionKey } from "../../features/targets/targets";
import { availableImports, type SessionImport } from "../../features/workspace/sessionImport";
import { localizedErrorText } from "../../lib/errors";
import { searchTerms } from "../../lib/searchTerms";
import { displayWorkingDirectory } from "../../lib/shellState";
import type { SessionListResponse, SessionSummary } from "../../lib/types";
import { QuickInput } from "../commands/QuickInput";
import { QuickInputFrame } from "../commands/QuickInputFrame";
import { InlineFeedback } from "../feedback/InlineFeedback";
import { DirectoryLabel } from "../ui/DirectoryLabel";
import { SearchLabel } from "../ui/SearchLabel";
import { handleSessionFilterKeys, SessionFilter } from "./SessionFilter";
import "./sessionImportPicker.css";

export interface ImportActions {
  onAdd(entries: readonly SessionImport[]): Promise<void> | false;
  onRetrySave(): Promise<void>;
  onClose(): void;
}

interface Props extends ImportActions {
  title: string;
  discovery: SessionListResponse;
  known: readonly SessionSummary[];
  onBack(): void;
}

// The workspace publishes additions before the write finishes. Keep the batch
// visible while saving and retry the write without importing those rows twice.
type Submission = { entries: SessionImport[]; error?: DisplayText };

export function SessionImportPicker({ discovery, known, ...actions }: Props) {
  const { t } = useLocale();
  const available = useMemo(() => availableImports(discovery, known), [discovery, known]);
  const [submission, setSubmission] = useState<Submission | null>(null);
  if (!available.length && !submission) {
    return <QuickInput title={actions.title} description={t("session_import.no_more")}
      mode={{ kind: "pick", choices: [{ id: "done", label: t("session_import.done") }] }}
      onSubmit={actions.onClose} onBack={actions.onBack} onCancel={actions.onClose} />;
  }
  return <ImportChoices {...actions} available={available} submission={submission} setSubmission={setSubmission} />;
}

function ImportChoices({ title, available, submission, setSubmission, onAdd, onRetrySave, onClose, onBack }:
  Omit<Props, "discovery" | "known"> & {
    available: SessionImport[];
    submission: Submission | null;
    setSubmission(value: Submission): void;
  }) {
  const { t, locale, formatText } = useLocale();
  const [checked, setChecked] = useState<ReadonlySet<string>>(new Set());
  const [query, setQuery] = useState("");
  const [unavailable, setUnavailable] = useState(false);
  const field = useRef<HTMLInputElement>(null);
  const list_id = useId();
  const list = useRef<HTMLDivElement>(null);
  const submit_button = useRef<HTMLButtonElement>(null);
  const pending = !!submission && !submission.error;
  const entries = submission?.entries ?? available.filter(({ session }) => checked.has(sessionKey(session)));
  const matches = !submission && searchTerms(query, locale);
  const rows = (submission?.entries ?? available).flatMap(({ session, shell_state }) => {
    const directory = shell_state && displayWorkingDirectory(shell_state);
    return !matches || matches(session.name, directory, session.session_id)
      ? [{ session, key: sessionKey(session), directory }] : [];
  });
  const hidden = entries.length - rows.filter(({ key }) => checked.has(key)).length;
  const can_submit = entries.length > 0 && !pending;

  useLayoutEffect(() => {
    if (list.current) list.current.scrollTop = 0;
  }, [query, submission]);
  useLayoutEffect(() => {
    if (submission?.error) submit_button.current?.focus();
    else if (pending) list.current?.focus();
  }, [submission, pending]);

  function toggle(key: string) {
    if (submission) return;
    setChecked((previous) => {
      const next = new Set(previous);
      if (next.has(key)) next.delete(key);
      else next.add(key);
      return next;
    });
  }

  function dismiss() {
    if (pending) return;
    if (!query || submission) return onClose();
    setQuery("");
    field.current?.focus();
  }

  async function save() {
    if (!can_submit) return;
    try {
      const write = submission ? onRetrySave() : onAdd(entries);
      if (write === false) {
        setUnavailable(true);
        return;
      }
      setSubmission({ entries });
      await write;
      onClose();
    } catch (failure) {
      setSubmission({ entries, error: message("session_import.save_failed", { detail: localizedErrorText(failure) }) });
    }
  }

  const category = t("command.category_dialog");
  const dispatcher = useCommandScope({ commands: [
    { id: QUICK_INPUT_IDS.cancel, category, title: t("dialog.command_cancel"), enabled: !pending, run: dismiss },
    { id: QUICK_INPUT_IDS.back, category, title: t("dialog.command_back"), enabled: !submission, run: onBack },
    { id: QUICK_INPUT_IDS.accept, category, title: t("dialog.command_accept"), enabled: can_submit, run: save },
  ] });
  const submit = () => dispatcher.execute(QUICK_INPUT_IDS.accept);

  return <QuickInputFrame title={title} className="session-import-picker" onDismiss={() => { if (!pending) onClose(); }}
    onKeyDown={(event) => {
      if (event.key === "Escape") {
        event.preventDefault();
        dismiss();
        return;
      }
      if (submission) return;
      if (event.key === "Enter" && event.target instanceof HTMLInputElement) {
        event.preventDefault();
        if (event.target.type === "checkbox") toggle(event.target.value);
        else list.current?.querySelector<HTMLInputElement>("input")?.focus();
        return;
      }
      handleSessionFilterKeys(event, { field: field.current, list: list.current, row_selector: 'input[type="checkbox"]' });
    }}>
    <header className="quick-input-heading">
      {!submission && <button type="button" aria-label={t("dialog.previous")} onClick={onBack}>←</button>}
      <strong title={title}>{title}</strong>
      <button type="button" disabled={pending} onClick={onClose}>{t(submission ? "common.close" : "dialog.cancel")}</button>
    </header>
    {!submission && <>
      <p className="quick-input-description">{t("session_import.available")}</p>
      <div className="session-import-tools">
        <SessionFilter input_ref={field} list_id={list_id} auto_focus
          query={query} on_query={setQuery} label={t("session_import.filter")} />
        <span aria-live="polite">{t("workspace.session_count", { count: rows.length, total: available.length })}</span>
      </div>
    </>}
    <div className="session-import-results" id={list_id} ref={list} tabIndex={-1}
      role="group" aria-label={title}>
      {!rows.length && <p className="session-filter-empty" role="status">{t("session_import.no_matches")}</p>}
      {rows.map(({ key, session, directory }) => (
        <label key={key} className="session-import-row">
          <input type="checkbox" checked={checked.has(key)} value={key} disabled={!!submission}
            onChange={() => toggle(key)} />
          <span className="session-import-copy">
            <strong title={session.name}><SearchLabel text={session.name} query={query} /></strong>
            {directory && <DirectoryLabel directory={directory} query={query} />}
          </span>
          <code title={session.session_id}><SearchLabel text={session.session_id} query={query} /></code>
        </label>
      ))}
    </div>
    {unavailable && !submission && <InlineFeedback>{t("workspace.not_available")}</InlineFeedback>}
    {submission?.error && <InlineFeedback>{formatText(submission.error)}</InlineFeedback>}
    <footer className="quick-input-actions">
      <span role="status">{pending ? t("session_import.saving") : hidden > 0
        ? t("session_import.hidden", { count: hidden }) : t("session_import.selected", { count: entries.length })}</span>
      <button type="button" className="session-import-submit button-primary" ref={submit_button}
        disabled={!can_submit} onClick={submit}>
        {submission?.error ? t("session_import.retry_save") : t("session_import.add", { count: entries.length })}
      </button>
    </footer>
  </QuickInputFrame>;
}
