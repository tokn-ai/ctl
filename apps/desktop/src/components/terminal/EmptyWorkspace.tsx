import { useId, useSyncExternalStore } from "react";
import type { CommandDispatcher } from "../../features/commands/CommandDispatcher";
import { COMMAND_IDS } from "../../features/commands/commandIds";
import { useLocale } from "../../features/i18n/LocaleContext";
import { sessionKey, targetKey, targetLabel } from "../../features/targets/targets";
import { displayWorkingDirectory } from "../../lib/shellState";
import type { SessionSummary, ShellStateSummary, WorkspaceHost } from "../../lib/types";
import { Icon } from "../ui/Icon";
import { DirectoryLabel } from "../ui/DirectoryLabel";
import "./WorkspaceStart.css";

interface EmptyWorkspaceProps {
  sessions: readonly SessionSummary[];
  hosts: readonly WorkspaceHost[];
  connectable_host_keys: ReadonlySet<string>;
  shell_states: ReadonlyMap<string, ShellStateSummary>;
  dispatcher: CommandDispatcher;
}

export function EmptyWorkspace({ sessions, hosts, connectable_host_keys, shell_states, dispatcher }: EmptyWorkspaceProps) {
  const { locale, t } = useLocale();
  useSyncExternalStore(dispatcher.subscribe, dispatcher.snapshot);
  const title_id = useId();
  const remembered_id = useId();
  const hosts_by_id = new Map(hosts.map((host) => [host.host_id, host]));
  const remembered = sessions.filter(({ status, target }) =>
    status !== "missing" && status !== "exited" &&
    (target.kind === "local" || connectable_host_keys.has(targetKey(target))));

  return (
    <section className="workspace-start empty-workspace" aria-labelledby={title_id}>
      <div className="workspace-start-content">
        <h2 id={title_id}><Icon name="terminal" size={25} />{t("workspace.empty_title")}</h2>
        <div className="workspace-start-actions">
          <button type="button" className="button-primary"
            disabled={!dispatcher.canExecute(COMMAND_IDS.newShell)} onClick={() => dispatcher.execute(COMMAND_IDS.newShell)}>
            <Icon name="plus" />{t("command.new_shell")}
          </button>
          <button type="button"
            disabled={!dispatcher.canExecute(COMMAND_IDS.addExistingSession)} onClick={() => dispatcher.execute(COMMAND_IDS.addExistingSession)}>
            <Icon name="plug" />{t("command.add_existing")}
          </button>
        </div>
        {remembered.length > 0 && <>
          <h3 id={remembered_id}>{t("workspace.remembered_sessions")}</h3>
          <ul className="empty-workspace-sessions" aria-labelledby={remembered_id}>
            {remembered.map((session) => {
              const session_key = sessionKey(session);
              const shell = shell_states.get(session_key);
              const directory = shell && displayWorkingDirectory(shell);
              const target = session.target;
              const host_label = target.kind === "local" ? t("shell.local")
                : hosts_by_id.get(target.host_id ?? "")?.name ?? targetLabel(target, locale);
              const args = { session_key };
              return (
                <li key={session_key}>
                  <button type="button" disabled={!dispatcher.canExecute(COMMAND_IDS.selectSession, args)}
                    onClick={() => dispatcher.execute(COMMAND_IDS.selectSession, args)}>
                    <Icon name={target.kind === "local" ? "monitor" : "server"} />
                    <span className="empty-workspace-session">
                      <strong title={session.name}>{session.name}</strong>
                      <span className="empty-workspace-session-detail">
                        <span title={host_label}>{host_label}</span>
                        {directory && <>
                          <span aria-hidden="true">·</span>
                          <DirectoryLabel directory={directory} />
                        </>}
                      </span>
                    </span>
                    <Icon name="chevron_right" size={14} />
                  </button>
                </li>
              );
            })}
          </ul>
        </>}
      </div>
    </section>
  );
}
