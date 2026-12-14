import { COMMAND_IDS } from "../../features/commands/commandIds";
import { useLocale } from "../../features/i18n/LocaleContext";
import { sessionHasEnded, terminationBlockReason } from "../../features/sessions/sessionObservation";
import { targetLabel } from "../../features/targets/targets";
import type { SessionSummary, ViewLayout } from "../../lib/types";
import { QuickInput } from "../commands/QuickInput";
import { DirectoryLabel } from "../ui/DirectoryLabel";
import { Icon } from "../ui/Icon";
import { paneCount, SessionIcon } from "./SessionIcon";
import "./SessionActionDialog.css";

export type SessionAction = "remove" | "terminate";

export interface SessionActionFolder {
  display: string;
  focused: boolean;
}

interface Props {
  action: SessionAction;
  session?: SessionSummary;
  folder?: SessionActionFolder;
  host_paused?: boolean;
  layout?: ViewLayout;
  tab_open: boolean;
  shortcut: string;
  on_confirm(session: SessionSummary): void | Promise<void>;
  on_cancel(): void;
}

export function SessionActionTarget({ session, folder, layout, pane }: {
  session: SessionSummary;
  folder?: SessionActionFolder;
  layout?: ViewLayout;
  pane?: { terminal_id: string; index: number };
}) {
  const { locale, t } = useLocale();
  const count = layout ? paneCount(layout) : 0;
  return <span className="session-action-target">
    <span className="session-action-identity">
      <span aria-hidden="true">
        {count > 1
          ? <SessionIcon layout={layout} focused_terminal_id={pane?.terminal_id} size={pane ? 24 : 19} decorative />
          : <Icon name="terminal" />}
      </span>
      <strong><bdi>{session.name}</bdi></strong>
      <span aria-hidden="true">·</span>
      <bdi>{targetLabel(session.target, locale)}</bdi>
    </span>
    {count > 1 && <span className="session-action-panes">
      {pane ? t("pane.number_of", { index: pane.index, count }) : t("session.last_seen_panes", { count })}
    </span>}
    {folder && <span className="session-action-folder">
      <span>{t(folder.focused ? "session.focused_pane_folder" : "shell.last_known_folder")}</span>
      <DirectoryLabel directory={folder.display} />
    </span>}
  </span>;
}

export function SessionActionDialog({ action, session, folder, host_paused, layout, tab_open, shortcut, on_confirm, on_cancel }: Props) {
  const { t } = useLocale();
  const terminate = action === "terminate";
  const title = t(terminate ? "shell.terminate_session" : "shell.remove_from_workspace");
  const ended = !!session && sessionHasEnded(session);
  const blocked = terminate && session ? terminationBlockReason(session, host_paused) : undefined;
  const disabled = !session || !!blocked;
  function description() {
    if (terminate) return t(blocked ?? "shell.terminate_confirm");
    if (ended) return t(tab_open ? "shell.forget_ended_and_close" : "shell.forget_ended");
    return t(tab_open ? "shell.forget_and_close" : "shell.forget_saved");
  }

  return <QuickInput
    title={title}
    description={session ? <>
      <SessionActionTarget session={session} folder={folder} layout={ended ? undefined : layout} />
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
