import { useId, useLayoutEffect, useRef, useState, useSyncExternalStore } from "react";
import type { CommandDispatcher } from "../../features/commands/CommandDispatcher";
import { COMMAND_IDS } from "../../features/commands/commandIds";
import { useLocale } from "../../features/i18n/LocaleContext";
import { sessionKey, targetKey, targetLabel } from "../../features/targets/targets";
import { searchTerms } from "../../lib/searchTerms";
import { displayWorkingDirectory } from "../../lib/shellState";
import type { SessionSummary, ShellStateSummary, WorkspaceHost } from "../../lib/types";
import { handleSessionFilterKeys, SessionFilter } from "../sessions/SessionFilter";
import { DirectoryLabel } from "../ui/DirectoryLabel";
import { SearchLabel } from "../ui/SearchLabel";
import { Icon } from "../ui/Icon";
import "./WorkspaceStart.css";

interface EmptyWorkspaceProps {
  sessions: readonly SessionSummary[];
  hosts: readonly WorkspaceHost[];
  connectable_host_keys: ReadonlySet<string>;
  shell_states: ReadonlyMap<string, ShellStateSummary>;
  dispatcher: CommandDispatcher;
}

export function EmptyWorkspace({ sessions, hosts, connectable_host_keys, shell_states, dispatcher }: EmptyWorkspaceProps) {
  const { t } = useLocale();
  useSyncExternalStore(dispatcher.subscribe, dispatcher.snapshot);
  const title_id = useId();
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
        {remembered.length > 0 && (
          <RememberedSessions sessions={remembered} hosts={hosts} shell_states={shell_states} dispatcher={dispatcher} />
        )}
      </div>
    </section>
  );
}

type RememberedProps = Omit<EmptyWorkspaceProps, "connectable_host_keys">;

function RememberedSessions({ sessions, hosts, shell_states, dispatcher }: RememberedProps) {
  const { locale, t } = useLocale();
  const heading_id = useId();
  const list_id = useId();
  const search = useRef<HTMLInputElement>(null);
  const list = useRef<HTMLUListElement>(null);
  const [query, setQuery] = useState("");
  const matches = searchTerms(query, locale);
  const hosts_by_id = new Map(hosts.map((host) => [host.host_id, host.name]));
  const rows = sessions.map((session) => {
    const session_key = sessionKey(session);
    const shell = shell_states.get(session_key);
    const directory = shell && displayWorkingDirectory(shell);
    const { name, target } = session;
    const local = target.kind === "local";
    const host = local ? t("shell.local") : hosts_by_id.get(target.host_id ?? "") ?? targetLabel(target, locale);
    return { session_key, name, local, host, directory };
  }).filter(({ name, host, directory }) => !matches || matches(name, host, directory));

  useLayoutEffect(() => {
    if (list.current) list.current.scrollTop = 0;
  }, [query]);

  return (
    <div className="remembered-sessions" onKeyDown={(event) => handleSessionFilterKeys(event, {
      field: search.current, list: list.current, row_selector: "button",
      dismiss() {
        setQuery("");
        search.current?.focus();
      },
    })}>
      <h3>
        <span id={heading_id}>{t("workspace.remembered_sessions")}</span>
        <span aria-live="polite" aria-atomic="true">
          {matches ? t("workspace.session_count", { count: rows.length, total: sessions.length }) : sessions.length}
        </span>
      </h3>
      {(sessions.length > 4 || query) && (
        <SessionFilter input_ref={search} list_id={list_id} label={t("workspace.filter_sessions")}
          query={query} on_query={setQuery} />
      )}
      <ul ref={list} id={list_id} className="empty-workspace-sessions" aria-labelledby={heading_id}>
        {rows.length === 0 && (
          <li><p className="session-filter-empty" role="status">{t("workspace.no_matching_sessions")}</p></li>
        )}
        {rows.map(({ session_key, name, local, host, directory }) => {
          const args = { session_key };
          return (
            <li key={session_key}>
              <button type="button" disabled={!dispatcher.canExecute(COMMAND_IDS.selectSession, args)}
                aria-label={[name, host, directory].filter(Boolean).join(" ")}
                onClick={() => dispatcher.execute(COMMAND_IDS.selectSession, args)}>
                <Icon name={local ? "monitor" : "server"} />
                <span className="empty-workspace-session">
                  <span className="empty-workspace-session-heading">
                    <strong title={name}><SearchLabel text={name} query={query} /></strong>
                    <span title={host}><SearchLabel text={host} query={query} /></span>
                  </span>
                  {directory && <DirectoryLabel directory={directory} query={query} />}
                </span>
                <Icon name="chevron_right" size={14} />
              </button>
            </li>
          );
        })}
      </ul>
    </div>
  );
}
