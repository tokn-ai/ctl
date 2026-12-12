import { useLocale } from "../../features/i18n/LocaleContext";
import { ControlPopover } from "../ui/ControlPopover";
import { useId, useMemo, useRef, useState } from "react";
import { Icon } from "../ui/Icon";
import { SearchLabel } from "../ui/SearchLabel";
import { buildSidebarSessions, sidebarTaskKey } from "../../features/sessions/sidebarSessions";
import { tabDirectoryLabels } from "../../features/tabs/tabDirectories";
import { readPreference, savePreference } from "../../lib/displayPreferences";
import { displayWorkingDirectory } from "../../lib/shellState";
import { SessionListFrame } from "./SessionListFrame";
import { SessionRow } from "./SessionRow";
import { HostHeader } from "./HostHeader";
import { InlineFeedback } from "../feedback/InlineFeedback";
import { isObservationTime, useLastSeenClock } from "../../features/sessions/lastSeen";
import type { ErrorDetails } from "../../lib/errors";
import type {
  ConnectionTarget,
  AttachmentViewState,
  HostConnectionStatus,
  ManagedTask,
  SessionSummary,
  ShellStateSummary,
  WorkspaceHost,
  ViewLayout,
} from "../../lib/types";
import {
  sessionKey,
  targetKey,
  targetLabel,
} from "../../features/targets/targets";

const compact_key = "ctmux.desktop.compact_sessions";

interface SessionSidebarProps {
  targets: readonly ConnectionTarget[];
  hosts?: readonly WorkspaceHost[];
  host_colors?: Readonly<Record<string, string>>;
  color_picker_disabled?: boolean;
  on_host_color_change?(host_id: string, color: string | undefined): void;
  /** Hosts with at least one available saved connection method. */
  connectableHostKeys?: ReadonlySet<string>;
  targetErrors: ReadonlyMap<string, ErrorDetails>;
  hostConnections?: ReadonlyMap<string, HostConnectionStatus>;
  attachmentStates?: ReadonlyMap<string, AttachmentViewState>;
  sessions: SessionSummary[];
  interactiveTasks?: ManagedTask[];
  shellStates: ReadonlyMap<string, ShellStateSummary>;
  session_layouts?: ReadonlyMap<string, ViewLayout>;
  selectedSessionKey: string | null;
  unseen_output_keys?: ReadonlySet<string>;
  openTabSessionKeys: ReadonlySet<string>;
  loading: boolean;
  list_error?: string | null;
  on_retry?(): void;
  creating: boolean;
  closingSessionKeys: ReadonlySet<string>;
  disconnectingSessionKey: string | null;
  onRefresh(): void;
  on_archives?(): void;
  onSelect(session: SessionSummary): void;
  onNewShell(target?: ConnectionTarget): void;
  onDisconnect(session: SessionSummary): void;
  onRequestClose(session: SessionSummary): void;
  onAddHost(): void;
  onChooseHost?(): void;
  onHostSettings?(target: ConnectionTarget): void;
  onConnectHost(target: ConnectionTarget): void;
  onDisconnectHost?(target: ConnectionTarget): void;
  onPortForward?(target: ConnectionTarget): void;
  onAddExisting(): void;
  onForget(session: SessionSummary): void;
  onSelectTask?(task: ManagedTask): void;
  onStopTask?(task: ManagedTask): void;
}

export function SessionSidebar({
  targets,
  hosts = [],
  host_colors = {},
  color_picker_disabled = false,
  on_host_color_change,
  connectableHostKeys,
  targetErrors,
  hostConnections,
  attachmentStates,
  sessions,
  interactiveTasks = [],
  shellStates,
  session_layouts,
  selectedSessionKey,
  unseen_output_keys,
  openTabSessionKeys,
  loading,
  list_error,
  on_retry,
  creating,
  closingSessionKeys,
  disconnectingSessionKey,
  onRefresh,
  on_archives,
  onSelect,
  onNewShell,
  onDisconnect,
  onRequestClose,
  onAddHost,
  onChooseHost,
  onHostSettings,
  onConnectHost,
  onDisconnectHost,
  onPortForward,
  onAddExisting,
  onForget,
  onSelectTask,
  onStopTask,
}: SessionSidebarProps) {
  const { t, locale, formatText } = useLocale();
  const groupId = useId();
  const active_row = useRef<HTMLDivElement>(null);
  const [collapsedHosts, setCollapsedHosts] = useState<ReadonlySet<string>>(
    () => new Set(),
  );
  const [filteredCollapsed, setFilteredCollapsed] = useState<ReadonlySet<string>>(() => new Set());
  const [query, setQuery] = useState("");
  const [compact, setCompact] = useState(() => readPreference(compact_key) === "true");
  const filtering = !!query.trim();
  // Share tab disambiguation, but compare all sessions on a host, even
  // those without open tabs. Search needs the full path for highlighting.
  const summaries = useMemo(() => {
    if (!compact || filtering) return null;
    const rows = sessions.map((session) => {
      const key = sessionKey(session);
      const shell = shellStates.get(key);
      return { key, host_key: targetKey(session.target), directory: shell ? displayWorkingDirectory(shell) : null };
    });
    const labels = tabDirectoryLabels(rows);
    return new Map(rows.map((row, index) => [row.key, { folder: labels[index] }]));
  }, [compact, filtering, sessions, shellStates]);
  const { task_sessions: taskSessions, groups: sessionGroups, selection } = buildSidebarSessions({
    targets, hosts, sessions, interactive_tasks: interactiveTasks, shell_states: shellStates, query, locale,
    selected_key: selectedSessionKey,
  });
  const now_ms = useLastSeenClock(sessionGroups.some((group) => group.sessions.some((session) =>
    isObservationTime(session.last_seen_at_ms) && attachmentStates?.get(sessionKey(session))?.phase !== "attached",
  )));
  const collapsed = filtering ? filteredCollapsed : collapsedHosts;

  function expandSelection() {
    if (!selection?.host_key) return;
    const key = selection.host_key;
    const setCollapsed = filtering && !selection.filtered_out ? setFilteredCollapsed : setCollapsedHosts;
    setCollapsed((current) => {
      if (!current.has(key)) return current;
      const next = new Set(current);
      next.delete(key);
      return next;
    });
  }

  function toggleHost(key: string) {
    const setCollapsed = filtering ? setFilteredCollapsed : setCollapsedHosts;
    setCollapsed((current) => {
      const next = new Set(current);
      if (next.has(key)) {
        next.delete(key);
      } else {
        next.add(key);
      }
      return next;
    });
  }

  return (
    <SessionListFrame
      selected_key={selectedSessionKey}
      reveal={selection && selectedSessionKey && !closingSessionKeys.has(selectedSessionKey) ? {
        clear_filter: selection.filtered_out, expand: expandSelection,
      } : undefined}
      compact={compact}
      on_compact={(value) => {
        setCompact(value);
        savePreference(compact_key, value ? "true" : null);
      }}
      active_row={active_row}
      query={query}
      on_query={(value) => {
        setQuery(value);
        if (filteredCollapsed.size) setFilteredCollapsed(new Set());
      }}
      actions={<>
        <ControlPopover label={t("sidebar.manage_sessions")} trigger_content={<Icon name="plus" />} placement="below" close_on_select>
          <button type="button" onClick={() => onNewShell()} disabled={creating}><Icon name="terminal" />{t("sidebar.new_shell")}</button>
          <button type="button" onClick={onAddExisting} aria-label={t("sidebar.add_existing")}><Icon name="plug" />{t("sidebar.attach")}</button>
          <button type="button" onClick={onAddHost}><Icon name="server" />{t("sidebar.add_host")}</button>
          {onChooseHost && <button type="button" onClick={onChooseHost} aria-label={t("sidebar.choose_host")}><Icon name="plug" />{t("sidebar.connect_host")}</button>}
          {on_archives && <button type="button" onClick={on_archives} aria-label={t("sidebar.archives_label")}><Icon name="archive" />{t("sidebar.archives")}</button>}
        </ControlPopover>
        <button
          className="icon-button"
          type="button"
          onClick={onRefresh}
          disabled={loading}
          aria-label={t("sidebar.refresh")}
          title={t("sidebar.refresh")}
        >
          <Icon name="refresh" />
        </button>
      </>}
    >
      {list_error ? <InlineFeedback action={{ label: t("sidebar.retry_sessions"), on_click: on_retry ?? onRefresh, disabled: loading }}>
        {t("sidebar.refresh_failed", { detail: list_error, cached: String(sessions.length > 0) })}
      </InlineFeedback> : null}
      {loading && sessions.length === 0 ? (
        <p className="sidebar-state">{t("sidebar.loading")}</p>
      ) : null}

      {filtering && !sessionGroups.length && !taskSessions.length && !loading && (
        <p role="status" className="session-filter-empty">{t("sidebar.no_matches")}</p>
      )}

      {taskSessions.length > 0 ? (
        <section className="session-group" aria-labelledby="session-group-tasks">
          <h3 id="session-group-tasks">
            {t("sidebar.tasks")} <span>{taskSessions.length}</span>
          </h3>
          {taskSessions.map((task) => {
            const run = task.active_run!;
            const tab_key = sidebarTaskKey(task);
            const selected = selectedSessionKey === tab_key;
            const unseen = unseen_output_keys?.has(tab_key);
            const output_hint = unseen ? t("tabs.unseen_output") : undefined;
            return (
              <div
                className={`session-row task-session-row ${selected ? "active" : ""}`}
                data-unseen-output={unseen || undefined}
                key={task.task_id}
                ref={selected ? active_row : undefined}
              >
                <button
                  className="session-select"
                  data-search-key={tab_key}
                  type="button"
                  onClick={() => onSelectTask?.(task)}
                  aria-current={selected ? "true" : undefined}
                  aria-label={t("sidebar.interactive_task", { name: task.definition.name })}
                  aria-description={output_hint}
                  title={[task.definition.name, output_hint].filter(Boolean).join("\n")}
                >
                  <Icon name="tasks" class_name="session-icon" />
                  <span className="session-copy">
                    <strong><SearchLabel text={task.definition.name} query={query} /></strong>
                    <small>{t("sidebar.task_status", { status: t(`tasks.state_${run.state}`) })}</small>
                  </span>
                </button>
                <div className="session-actions">
                  <button
                    className="session-action session-close"
                    type="button"
                    onClick={() => onStopTask?.(task)}
                    aria-label={t("sidebar.stop_task", { name: task.definition.name })}
                    title={t("sidebar.stop_task_hint")}
                  >
                    <Icon name="stop" size={14} />
                  </button>
                </div>
              </div>
            );
          })}
        </section>
      ) : null}
      {sessionGroups.map(({ target, host, sessions: groupSessions }) => {
        const key = targetKey(target);
        const host_id = target.kind === "local" ? "local" : target.host_id ?? key;
        const can_expand = groupSessions.length > 0;
        const expanded = can_expand && !collapsed.has(key);
        const active_child = expanded || !selectedSessionKey ? undefined
          : groupSessions.find((session) => sessionKey(session) === selectedSessionKey);
        const unseen_count = !expanded && unseen_output_keys?.size
          ? groupSessions.filter((session) => unseen_output_keys.has(sessionKey(session))).length
          : 0;
        const childrenId = `${groupId}-${encodeURIComponent(key)}`;
        const connection = target.kind === "ssh"
          ? hostConnections?.get(target.host_id ?? "")
          : undefined;
        const host_error = targetErrors.get(key);
        return (
          <section
            className="session-group host-group"
            key={key}
            aria-label={t("sidebar.host_sessions", { host: targetLabel(target, locale) })}
          >
            <HostHeader
              target={target}
              source_kind={host?.source}
              connection={connection}
              error={host_error}
              connectable={connectableHostKeys?.has(key)}
              session_count={groupSessions.length}
              unseen_count={unseen_count}
              active_session={active_child?.name}
              active_row={active_child ? active_row : undefined}
              children_id={childrenId}
              expanded={expanded}
              query={query}
              color={host_colors[host_id]}
              color_picker_disabled={color_picker_disabled}
              creating={creating}
              on_toggle={() => toggleHost(key)}
              on_color_change={(color) => on_host_color_change?.(host_id, color)}
              on_new_shell={onNewShell}
              on_connect={onConnectHost}
              on_disconnect={onDisconnectHost}
              on_forward={onPortForward}
              on_settings={onHostSettings}
            />
            {host_error ? <InlineFeedback action={{ label: t("sidebar.retry_host"), on_click: on_retry ?? onRefresh, disabled: loading }}>
              {t("sidebar.host_failed", { detail: formatText(host_error.message), cached: String(groupSessions.length > 0) })}
            </InlineFeedback> : null}
            {can_expand && <div className="host-group-children" id={childrenId} hidden={!expanded}>
              {groupSessions.map((session) => {
                const identity = sessionKey(session);
                return (
                  <SessionRow
                    key={identity}
                    session_key={identity}
                    summary={summaries?.get(identity)}
                    query={query}
                    active_row={expanded ? active_row : undefined}
                    session={session}
                    shell_state={shellStates.get(identity)}
                    layout={session_layouts?.get(identity)}
                    selected={identity === selectedSessionKey}
                    unseen_output={unseen_output_keys?.has(identity)}
                    closing={closingSessionKeys.has(identity)}
                    disconnecting={identity === disconnectingSessionKey}
                    tab_open={openTabSessionKeys.has(identity)}
                    attachment={attachmentStates?.get(identity)}
                    now_ms={now_ms}
                    on_select={onSelect}
                    on_forget={onForget}
                    on_disconnect={onDisconnect}
                    on_close={onRequestClose}
                  />
                );
              })}
            </div>}
          </section>
        );
      })}
    </SessionListFrame>
  );
}
