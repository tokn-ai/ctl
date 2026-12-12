import { useId, useLayoutEffect, useRef, useState, useSyncExternalStore } from "react";
import type { CommandDispatcher } from "../../features/commands/CommandDispatcher";
import { COMMAND_IDS } from "../../features/commands/commandIds";
import { useLocale } from "../../features/i18n/LocaleContext";
import { sessionHasEnded } from "../../features/sessions/sessionObservation";
import { sessionKey, targetKey, targetLabel } from "../../features/targets/targets";
import type { WorkspaceTabSummary } from "../../features/workspace/workspaceTabs";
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
  recently_closed?: readonly WorkspaceTabSummary[];
  sessions_visible?: boolean;
  reopen_shortcut?: string;
}

export function EmptyWorkspace({
  sessions, hosts, connectable_host_keys, shell_states, dispatcher, recently_closed = [], sessions_visible, reopen_shortcut,
}: EmptyWorkspaceProps) {
  const { t } = useLocale();
  useSyncExternalStore(dispatcher.subscribe, dispatcher.snapshot);
  const title_id = useId();
  const remembered = sessions.filter((session) =>
    !sessionHasEnded(session) &&
    (session.target.kind === "local" || connectable_host_keys.has(targetKey(session.target))));

  function openDialog(trigger: HTMLButtonElement, command: string) {
    // WebKit does not focus clicked buttons. Give Escape an explicit origin.
    trigger.focus({ preventScroll: true });
    dispatcher.execute(command);
  }

  return (
    <section className="workspace-start empty-workspace" aria-labelledby={title_id}>
      <div className="workspace-start-content">
        <div className="workspace-start-heading">
          <h2 id={title_id}><Icon name="terminal" size={25} />{t("workspace.empty_title")}</h2>
          <button type="button" className="workspace-archives" aria-label={t("archive.title")}
            title={t("archive.description")} disabled={!dispatcher.canExecute(COMMAND_IDS.showArchives)}
            onClick={(event) => openDialog(event.currentTarget, COMMAND_IDS.showArchives)}>
            <Icon name="archive" />{t("sidebar.archives")}
          </button>
        </div>
        <div className="workspace-start-actions">
          <button type="button" className="button-primary"
            disabled={!dispatcher.canExecute(COMMAND_IDS.newShell)}
            onClick={(event) => openDialog(event.currentTarget, COMMAND_IDS.newShell)}>
            <Icon name="plus" />{t("sidebar.new_shell")}
          </button>
          <button type="button"
            disabled={!dispatcher.canExecute(COMMAND_IDS.addExistingSession)}
            onClick={(event) => openDialog(event.currentTarget, COMMAND_IDS.addExistingSession)}>
            <Icon name="plug" />{t("command.add_existing")}
          </button>
        </div>
        {(remembered.length > 0 || recently_closed.length > 0) && (
          <WorkspaceLists sessions={remembered} hosts={hosts} shell_states={shell_states} dispatcher={dispatcher}
            recently_closed={recently_closed} sessions_visible={sessions_visible} reopen_shortcut={reopen_shortcut} />
        )}
      </div>
    </section>
  );
}

type WorkspaceListsProps = Omit<EmptyWorkspaceProps, "connectable_host_keys" | "recently_closed"> & {
  recently_closed: readonly WorkspaceTabSummary[];
};

function WorkspaceLists({
  sessions, hosts, shell_states, dispatcher, recently_closed, sessions_visible, reopen_shortcut,
}: WorkspaceListsProps) {
  const { locale, t } = useLocale();
  const [choice, setChoice] = useState<"recent" | "sessions" | null>(null);
  const both = sessions.length > 0 && recently_closed.length > 0;
  // When the host tree is already showing the sessions, lead with the other list.
  const preferred = choice ?? (sessions_visible ? "recent" : "sessions");
  const recent = both ? preferred === "recent" : recently_closed.length > 0;
  const list_id = useId();
  const search = useRef<HTMLInputElement>(null);
  const list = useRef<HTMLUListElement>(null);
  const [query, setQuery] = useState("");
  const filter = recent ? "" : query;
  const matches = searchTerms(filter, locale);
  const hosts_by_id = new Map(hosts.map((host) => [host.host_id, host.name]));
  const rows: readonly WorkspaceTabSummary[] = recent ? recently_closed : sessions.map((session) => {
    const tab_key = sessionKey(session);
    const shell = shell_states.get(tab_key);
    const directory = shell && displayWorkingDirectory(shell);
    const host = session.target.kind === "local" ? t("shell.local")
      : hosts_by_id.get(session.target.host_id ?? "") ?? targetLabel(session.target, locale);
    return { tab_key, name: session.name, host, kind: session.target.kind, pinned: false, directory };
  });
  const visible = matches ? rows.filter(({ name, host, directory }) => matches(name, host, directory)) : rows;
  const title = t(recent ? "workspace.recently_closed" : "workspace.remembered_sessions");
  const session_count = matches ? t("workspace.session_count", { count: visible.length, total: sessions.length }) : sessions.length;
  const command = recent ? COMMAND_IDS.reopenClosedTab : COMMAND_IDS.selectSession;

  useLayoutEffect(() => {
    if (list.current) list.current.scrollTop = 0;
  }, [recent, query]);

  return (
    <div className="remembered-sessions" onKeyDown={(event) => handleSessionFilterKeys(event, {
      field: search.current, list: list.current, row_selector: "button",
      dismiss() {
        setQuery("");
        search.current?.focus();
      },
    })}>
      {both ? (
        <div className="workspace-list-switch">
          <button type="button" aria-pressed={recent} aria-controls={list_id} onClick={() => setChoice("recent")}>
            {t("workspace.recently_closed")} <span>{recently_closed.length}</span>
          </button>
          <button type="button" aria-pressed={!recent} aria-controls={list_id} onClick={() => setChoice("sessions")}>
            {t("workspace.remembered_sessions")} <span aria-live="polite" aria-atomic="true">{session_count}</span>
          </button>
        </div>
      ) : (
        <h3>
          <span>{title}</span>
          <span aria-live="polite" aria-atomic="true">{recent ? recently_closed.length : session_count}</span>
        </h3>
      )}
      {!recent && (sessions.length > 4 || query) && (
        <SessionFilter input_ref={search} list_id={list_id} label={t("workspace.filter_sessions")}
          query={query} on_query={setQuery} />
      )}
      <ul ref={list} id={list_id} className="empty-workspace-sessions" aria-label={title}>
        {visible.length === 0 && (
          <li><p className="session-filter-empty" role="status">{t("workspace.no_matching_sessions")}</p></li>
        )}
        {visible.map(({ tab_key, kind, pinned, name, host, directory }, index) => {
          const args = recent ? { tab_key } : { session_key: tab_key };
          const label = [recent && t("command.reopen_closed_tab"), name, host, directory].filter(Boolean).join(" ");
          const description = [kind === "task" && t("shell.saved_task"), pinned && t("tabs.pinned")].filter(Boolean).join(", ");
          const icon = kind === "task" ? "tasks" : kind === "local" ? "monitor" : "server";
          return (
            <li key={tab_key}>
              <button type="button" className={recent ? "workspace-reopen" : undefined}
                disabled={!dispatcher.canExecute(command, args)}
                aria-label={label} aria-description={description || undefined}
                onClick={() => dispatcher.execute(command, args)}>
                <Icon name={icon} />
                <span className="empty-workspace-session">
                  <span className="empty-workspace-session-heading">
                    {pinned && <Icon name="pin" size={13} />}
                    <strong title={name}><SearchLabel text={name} query={filter} /></strong>
                    {recent && index === 0 && reopen_shortcut && <kbd>{reopen_shortcut}</kbd>}
                    <span title={host}><SearchLabel text={host} query={filter} /></span>
                  </span>
                  {directory && <DirectoryLabel directory={directory} query={filter} />}
                </span>
                <Icon name={recent ? "undo" : "chevron_right"} size={14} />
              </button>
            </li>
          );
        })}
      </ul>
    </div>
  );
}
