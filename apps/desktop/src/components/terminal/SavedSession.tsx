import { useId, useSyncExternalStore } from "react";
import type { CommandDispatcher } from "../../features/commands/CommandDispatcher";
import { COMMAND_IDS } from "../../features/commands/commandIds";
import { useLocale } from "../../features/i18n/LocaleContext";
import { sessionKey, targetKey, targetLabel } from "../../features/targets/targets";
import type { ConnectionTarget, SessionSummary, WorkspaceHost } from "../../lib/types";
import { Icon } from "../ui/Icon";
import "./WorkspaceStart.css";

interface SavedSessionProps {
  session: SessionSummary;
  host?: WorkspaceHost;
  is_connected(target: ConnectionTarget): boolean;
  connectable_host_keys: ReadonlySet<string>;
  directory: string | null;
  dispatcher: CommandDispatcher;
}

export function SavedSession({ session, host, is_connected, connectable_host_keys, directory, dispatcher }: SavedSessionProps) {
  const { locale, t } = useLocale();
  useSyncExternalStore(dispatcher.subscribe, dispatcher.snapshot);
  const title_id = useId();
  const { target } = session;
  const remote = target.kind === "ssh";
  const ended = session.status === "missing" || session.status === "exited";
  const unavailable = remote && !connectable_host_keys.has(targetKey(target));
  const close = ended || unavailable;
  const connected = remote && !close && is_connected(target);
  const method = connected && host?.connection_methods.find((item) => item.method_id === target.method_id);
  const multiple = (host?.connection_methods.length ?? 0) > 1;
  const session_args = { session_key: sessionKey(session) };
  const host_args = { target_key: targetKey(target) };
  const connect_host = {
    command: COMMAND_IDS.connectHost, args: host_args,
    label: multiple ? t("shell.choose_connection") : t("shell.connect_host"),
  };
  const primary = close
    ? { command: COMMAND_IDS.disconnect, args: session_args, label: t("shell.close_tab") }
    : !remote || connected
      ? { command: COMMAND_IDS.selectSession, args: session_args, label: t("shell.connect_session") }
      : connect_host;

  function activate() {
    // A suspended window can wake up with an old SSH observation still on screen.
    const action = connected && !is_connected(target) ? connect_host : primary;
    dispatcher.execute(action.command, action.args);
  }

  return (
    <section className="workspace-start saved-session" aria-labelledby={title_id}>
      <div className="workspace-start-content">
        <h2 id={title_id}><Icon name="terminal" size={25} /><bdi>{session.name}</bdi></h2>
        <dl>
          <dt>{t("command.category_host")}</dt>
          <dd><bdi>{remote ? targetLabel(target, locale) : t("shell.local")}</bdi></dd>
          {connected && <>
            <dt>{t("host_state.connection")}</dt>
            <dd>
              <span className="saved-session-connected" title={t("host_state.connected_hint")}>{t("host_state.connected")}</span>
              {method && <> · <bdi>{method.name}</bdi></>}
            </dd>
          </>}
          {!ended && directory && <>
            <dt>{t("shell.last_known_folder")}</dt>
            <dd><bdi dir="ltr">{directory}</bdi></dd>
          </>}
        </dl>
        {ended && <p role="status">{session.status === "missing" ? t("shell.session_missing") : t("shell.session_exited")}</p>}
        {unavailable && !ended && <p role="status">{t("shell.host_unavailable")}</p>}
        {remote && target.unavailable && !close && <p role="status">{t("shell.saved_connection_unavailable")}</p>}
        <div className="workspace-start-actions">
          <button type="button" className="button-primary" disabled={!dispatcher.canExecute(primary.command, primary.args)}
            onClick={activate}>
            <Icon name={close ? "close" : "plug"} />{primary.label}
          </button>
          {connected && multiple && <button type="button" disabled={!dispatcher.canExecute(connect_host.command, host_args)}
            onClick={() => dispatcher.execute(connect_host.command, host_args)}>
            {connect_host.label}
          </button>}
        </div>
      </div>
    </section>
  );
}
