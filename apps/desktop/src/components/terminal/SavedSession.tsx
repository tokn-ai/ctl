import { useId, useSyncExternalStore } from "react";
import type { CommandDispatcher } from "../../features/commands/CommandDispatcher";
import { COMMAND_IDS } from "../../features/commands/commandIds";
import { useLocale } from "../../features/i18n/LocaleContext";
import { sessionKey, targetKey, targetLabel } from "../../features/targets/targets";
import type { SessionSummary } from "../../lib/types";
import { Icon } from "../ui/Icon";
import "./WorkspaceStart.css";

interface SavedSessionProps {
  session: SessionSummary;
  connectable_host_keys: ReadonlySet<string>;
  directory: string | null;
  dispatcher: CommandDispatcher;
}

export function SavedSession({ session, connectable_host_keys, directory, dispatcher }: SavedSessionProps) {
  const { locale, t } = useLocale();
  useSyncExternalStore(dispatcher.subscribe, dispatcher.snapshot);
  const title_id = useId();
  const { target } = session;
  const remote = target.kind === "ssh";
  const ended = session.status === "missing" || session.status === "exited";
  const unavailable = remote && !connectable_host_keys.has(targetKey(target));
  const choose_method = remote && !!target.unavailable && !unavailable && !ended;
  const close = ended || unavailable;
  const command = close ? COMMAND_IDS.disconnect : remote ? COMMAND_IDS.connectHost : COMMAND_IDS.selectSession;
  const args = command === COMMAND_IDS.connectHost ? { target_key: targetKey(target) } : { session_key: sessionKey(session) };
  const label = close ? t("shell.close_tab") : choose_method ? t("shell.choose_connection")
    : remote ? t("shell.connect_host") : t("shell.connect_session");

  return (
    <section className="workspace-start saved-session" aria-labelledby={title_id}>
      <div className="workspace-start-content">
        <h2 id={title_id}><Icon name="terminal" size={25} /><bdi>{session.name}</bdi></h2>
        <dl>
          <dt>{t("command.category_host")}</dt>
          <dd><bdi>{remote ? targetLabel(target, locale) : t("shell.local")}</bdi></dd>
          {!ended && directory && <>
            <dt>{t("shell.last_known_folder")}</dt>
            <dd><bdi dir="ltr">{directory}</bdi></dd>
          </>}
        </dl>
        {ended && <p role="status">{session.status === "missing" ? t("shell.session_missing") : t("shell.session_exited")}</p>}
        {unavailable && !ended && <p role="status">{t("shell.host_unavailable")}</p>}
        {choose_method && <p role="status">{t("shell.saved_connection_unavailable")}</p>}
        <div className="workspace-start-actions">
          <button type="button" className="button-primary" disabled={!dispatcher.canExecute(command, args)}
            onClick={() => dispatcher.execute(command, args)}>
            <Icon name={close ? "close" : "plug"} />{label}
          </button>
        </div>
      </div>
    </section>
  );
}
