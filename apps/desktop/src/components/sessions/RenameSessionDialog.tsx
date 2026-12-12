import { useRef, useState } from "react";
import type { SessionSummary } from "../../lib/types";
import { errorCode, localizedErrorText } from "../../lib/errors";
import { useLocale } from "../../features/i18n/LocaleContext";
import { message, type DisplayText } from "../../features/i18n/messages";
import { QuickInput } from "../commands/QuickInput";
import { SessionActionTarget } from "./SessionActionDialog";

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

export function RenameSessionDialog({ session, on_rename, on_close }: {
  session: SessionSummary;
  on_rename(name: string): Promise<void>;
  on_close(): void;
}) {
  const { t, formatText } = useLocale();
  const [draft, setDraft] = useState(session.name);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<DisplayText | null>(null);
  const in_flight = useRef(false);

  async function rename(value: string) {
    if (in_flight.current) return;
    const name = value.trim();
    // The daemon validates bytes. All accepted characters are single-byte ASCII.
    if (!/^[a-zA-Z0-9._-]{1,64}$/.test(name)) {
      setError(message("session.rename_invalid_name"));
      return;
    }
    if (name === session.name) {
      on_close();
      return;
    }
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
    description={<SessionActionTarget session={session} />}
    mode={busy
      ? { kind: "progress", message: t("session.renaming") }
      : {
        kind: "input", label: t("session.rename_name"), initial_value: draft,
        select_initial: true, submit_label: t("session.rename_action"),
      }}
    error={error && formatText(error)}
    cancel_disabled={busy}
    onSubmit={rename}
    onChange={() => setError(null)}
    onCancel={on_close}
  />;
}
