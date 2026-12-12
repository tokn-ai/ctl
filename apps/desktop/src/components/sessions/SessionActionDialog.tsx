import { COMMAND_IDS } from "../../features/commands/commandIds";
import { useLocale } from "../../features/i18n/LocaleContext";
import { sessionHasEnded } from "../../features/sessions/sessionObservation";
import { targetLabel } from "../../features/targets/targets";
import type { SessionSummary } from "../../lib/types";
import { QuickInput } from "../commands/QuickInput";
import { Icon } from "../ui/Icon";
import "./SessionActionDialog.css";

export type SessionAction = "remove" | "terminate";

interface Props {
  action: SessionAction;
  session?: SessionSummary;
  tab_open: boolean;
  shortcut: string;
  on_confirm(session: SessionSummary): void | Promise<void>;
  on_cancel(): void;
}

export function SessionActionTarget({ session }: { session: SessionSummary }) {
  const { locale } = useLocale();
  return <span className="session-action-target">
    <Icon name="terminal" />
    <strong><bdi>{session.name}</bdi></strong>
    <span aria-hidden="true">·</span>
    <bdi>{targetLabel(session.target, locale)}</bdi>
  </span>;
}

export function SessionActionDialog({ action, session, tab_open, shortcut, on_confirm, on_cancel }: Props) {
  const { t } = useLocale();
  const terminate = action === "terminate";
  const title = t(terminate ? "shell.terminate_session" : "shell.remove_from_workspace");
  const ended = !!session && sessionHasEnded(session);
  const disabled = !session || (terminate && ended);
  function description() {
    if (terminate) return t(ended ? "command.session_ended" : "shell.terminate_confirm");
    if (ended) return t(tab_open ? "shell.forget_ended_and_close" : "shell.forget_ended");
    return t(tab_open ? "shell.forget_and_close" : "shell.forget_saved");
  }

  return <QuickInput
    title={title}
    description={session ? <>
      <SessionActionTarget session={session} />
      {description()}
      {terminate && !disabled && shortcut && <span className="session-confirm-shortcut">
        {t("shell.confirm_shortcut", { shortcut })}
      </span>}
    </> : t("command.confirmation_session_gone")}
    confirm_command_id={terminate ? COMMAND_IDS.close : undefined}
    mode={{ kind: "confirm", confirm_label: title, destructive: terminate, disabled }}
    onCancel={on_cancel}
    onSubmit={() => { if (session && !disabled) return on_confirm(session); }}
  />;
}
