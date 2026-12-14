import { useId, useRef, useState } from "react";
import type { SessionSummary } from "../../lib/types";
import { errorCode, localizedErrorText } from "../../lib/errors";
import { useLocale } from "../../features/i18n/LocaleContext";
import { message, type DisplayText } from "../../features/i18n/messages";
import { QuickInput } from "../commands/QuickInput";
import { SessionActionTarget, type SessionActionFolder } from "./SessionActionDialog";

const NAME_LIMIT = 64;

// ctmuxd validates bytes. Each allowed character is a single ASCII byte.
function nameIssue(name: string) {
  if (!name) return "session.rename_empty";
  if (/\s/.test(name)) return "session.rename_spaces";
  if (/[^a-zA-Z0-9._-]/.test(name)) return "session.rename_invalid_name";
  if (name.length > NAME_LIMIT) return "session.rename_too_long";
  return null;
}

function renameError(error: unknown): DisplayText {
  switch (errorCode(error)) {
    case "invalid_session_name": return message("session.rename_invalid_name");
    case "session_already_exists": return message("session.rename_name_taken");
    case "session_not_found": return message("session.rename_unavailable");
    case "session_rename_managed": return message("session.rename_managed");
    case "session_rename_unsupported": return message("session.rename_unsupported");
    default: return localizedErrorText(error);
  }
}

export function RenameSessionDialog({ session, folder, on_rename, on_close }: {
  session: SessionSummary;
  folder?: SessionActionFolder;
  on_rename(name: string): Promise<void>;
  on_close(): void;
}) {
  const { t, formatText } = useLocale();
  const [draft, setDraft] = useState(session.name);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<DisplayText | null>(null);
  const in_flight = useRef(false);
  const hint_id = useId();
  const name = draft.trim();
  const unchanged = name === session.name;
  const issue = unchanged ? null : nameIssue(name);

  async function rename() {
    if (in_flight.current || issue || unchanged) return;
    setDraft(name);
    setError(null);
    in_flight.current = true;
    setBusy(true);
    try {
      await on_rename(name);
      on_close();
    } catch (failure) {
      setError(renameError(failure));
    } finally {
      in_flight.current = false;
      setBusy(false);
    }
  }

  return <QuickInput
    title={t("command.rename_session")}
    description={<>
      <SessionActionTarget session={session} folder={folder} />
      {t("session.rename_shared")}
    </>}
    mode={busy
      ? { kind: "progress", message: t("session.renaming") }
      : {
        kind: "input", label: t("session.rename_name"), initial_value: draft,
        select_initial: true, placeholder: t("session.rename_name"), submit_label: t("session.rename_action"),
        submit_disabled: unchanged || !!issue, invalid: !!issue, described_by: hint_id,
        additional_field: <div id={hint_id} className="session-rename-hint" data-invalid={!!issue || undefined}>
          <span aria-live="polite">{t(issue ?? "session.rename_format")}</span>
          <span>{Array.from(name).length} / {NAME_LIMIT}</span>
        </div>,
      }}
    error={error && formatText(error)}
    cancel_disabled={busy}
    onSubmit={rename}
    onChange={(value) => {
      setDraft(value);
      setError(null);
    }}
    onCancel={on_close}
  />;
}
