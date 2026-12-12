import { useId, useLayoutEffect, useMemo, useRef, useState } from "react";
import { useCommandScope } from "../../features/commands/CommandContext";
import { QUICK_INPUT_IDS } from "../../features/commands/commandIds";
import { useLocale } from "../../features/i18n/LocaleContext";
import { message, type DisplayText } from "../../features/i18n/messages";
import { availableImports, type SessionImport } from "../../features/workspace/sessionImport";
import { localizedErrorText } from "../../lib/errors";
import type { SessionListResponse, SessionSummary } from "../../lib/types";
import { QuickInput } from "../commands/QuickInput";
import { QuickInputFrame } from "../commands/QuickInputFrame";
import { InlineFeedback } from "../feedback/InlineFeedback";
import { DirectoryLabel } from "../ui/DirectoryLabel";
import { SearchLabel } from "../ui/SearchLabel";
import { handleSessionFilterKeys, SessionFilter } from "./SessionFilter";
import { useImportSelection } from "./useImportSelection";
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
  const {
    rows, entries, checked, field, list, query, setFilter, reviewing,
    filtered, all_selected, hidden, toggle, toggleVisible, toggleReview,
  } = useImportSelection(available, submission?.entries, locale);
  const [unavailable, setUnavailable] = useState(false);
  const list_id = useId();
  const submit_button = useRef<HTMLButtonElement>(null);
  const pending = !!submission && !submission.error;
  const back = reviewing ? toggleReview : onBack;
  const can_submit = entries.length > 0 && !pending;

  useLayoutEffect(() => {
    if (submission?.error) submit_button.current?.focus();
    else if (pending) list.current?.focus();
  }, [submission, pending]);

  function dismiss() {
    if (pending) return;
    if (reviewing) return toggleReview();
    if (!query || submission) return onClose();
    setFilter("");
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
    { id: QUICK_INPUT_IDS.back, category, title: t("dialog.command_back"), enabled: !submission, run: back },
    { id: QUICK_INPUT_IDS.accept, category, title: t("dialog.command_accept"), enabled: can_submit, run: save },
  ] });
  const submit = () => dispatcher.execute(QUICK_INPUT_IDS.accept);

  return <QuickInputFrame title={title} className="session-import-picker" onDismiss={() => { if (!pending) onClose(); }}
    onKeyDown={(event) => {
      if (event.key === "Escape") {
        event.preventDefault();
        if (!event.repeat) dismiss();
        return;
      }
      if (submission) return;
      if (event.key === "Enter" && event.target instanceof HTMLInputElement) {
        event.preventDefault();
        if (event.target.type === "checkbox") toggle(event.target.value);
        else list.current?.querySelector<HTMLInputElement>("input")?.focus();
        return;
      }
      handleSessionFilterKeys(event, {
        field: field.current, list: list.current, row_selector: 'input[type="checkbox"]', allow_without_filter: reviewing,
      });
    }}>
    <header className="quick-input-heading">
      {!submission && <button type="button" aria-label={t("dialog.previous")} onClick={back}>←</button>}
      <strong title={title}>{title}</strong>
      <button type="button" disabled={pending} onClick={onClose}>{t(submission ? "common.close" : "dialog.cancel")}</button>
    </header>
    {!submission && <p className="quick-input-description">
      {t(reviewing ? "session_import.review_hint" : "session_import.available")}
    </p>}
    {!submission && !reviewing && <div className="session-import-tools">
      <SessionFilter input_ref={field} list_id={list_id} auto_focus
        query={query} on_query={setFilter} label={t("session_import.filter")} />
      <span aria-live="polite">{t("workspace.session_count", { count: rows.length, total: available.length })}</span>
      <button type="button" className="session-import-visible" disabled={!rows.length} onClick={toggleVisible}>
        {all_selected
          ? t(filtered ? "session_import.clear_matches" : "session_import.clear_all")
          : t(filtered ? "session_import.select_matches" : "session_import.select_all")}
      </button>
    </div>}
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
      {!submission && entries.length > 0 && <button type="button" className="session-import-review"
        aria-controls={list_id} onClick={toggleReview}>
        {t(reviewing ? "session_import.back_to_results" : "session_import.review")}
      </button>}
      <button type="button" className="session-import-submit button-primary" ref={submit_button}
        disabled={!can_submit} onClick={submit}>
        {submission?.error ? t("session_import.retry_save") : t("session_import.add", { count: entries.length })}
      </button>
    </footer>
  </QuickInputFrame>;
}
