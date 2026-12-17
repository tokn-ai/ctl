import { useLocale } from "../../features/i18n/LocaleContext";
import { useId, useMemo, useRef, useState, type Ref } from "react";
import { TaskSessionRow } from "./TaskSessionRow";
import { buildSidebarSessions, sidebarTaskKey } from "../../features/sessions/sidebarSessions";
import { orderedSidebarGroups, type useSidebarOrder } from "../../features/sessions/sidebarOrder";
import { useSidebarReorder } from "./useSidebarReorder";
import { readCollapsedHosts, rememberHostDisclosure, withHostDisclosure } from "../../features/sessions/collapsedHosts";
import { labelOffsets } from "../../features/tabs/sharedPrefixes";
import { tabDirectoryLabels } from "../../features/tabs/tabDirectories";
import { readPreference, savePreference } from "../../lib/displayPreferences";
import { displayWorkingDirectory } from "../../lib/shellState";
import { SessionListFrame, type SessionListHandle } from "./SessionListFrame";
import { SessionRow } from "./SessionRow";
import type { SessionTabProps } from "./SessionTabMarkers";
import { useMenuShortcut } from "../ui/menuShortcut";
import { COMMAND_IDS } from "../../features/commands/commandIds";
import type { MenuAction } from "../ui/ActionMenu";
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
  ordering: Pick<ReturnType<typeof useSidebarOrder>, "order" | "move">;
  list_ref?: Ref<SessionListHandle>;
  targets: readonly ConnectionTarget[];
  hosts?: readonly WorkspaceHost[];
  host_colors?: Readonly<Record<string, string>>;
  color_picker_disabled?: boolean;
  on_host_color_change?(host_id: string, color: string | undefined): void;
  /** Hosts with at least one available saved connection method. */
  connectableHostKeys?: ReadonlySet<string>;
  targetErrors: ReadonlyMap<string, ErrorDetails>;
  hostConnections?: ReadonlyMap<string, HostConnectionStatus>;
  isHostPaused?(target: ConnectionTarget): boolean;
  attachmentStates?: ReadonlyMap<string, AttachmentViewState>;
  sessions: SessionSummary[];
  interactiveTasks?: ManagedTask[];
  shellStates: ReadonlyMap<string, ShellStateSummary>;
  session_layouts?: ReadonlyMap<string, ViewLayout>;
  selectedSessionKey: string | null;
  unseen_output_keys?: ReadonlySet<string>;
  openTabKeys: ReadonlySet<string>;
  pinned_tab_keys?: ReadonlySet<string>;
  on_set_tab_pinned?(tab_key: string, pinned: boolean): void;
  loading: boolean;
  list_error?: string | null;
  on_retry?(): void;
  creating: boolean;
  closingSessionKeys: ReadonlySet<string>;
  closingTabKeys: ReadonlySet<string>;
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
  onAddExisting(target?: ConnectionTarget): void;
  onForget(session: SessionSummary): void;
  can_rename(key: string): boolean;
  on_rename(session: SessionSummary): void;
  folder_actions?(session: SessionSummary): MenuAction[];
  onSelectTask?(task: ManagedTask): void;
  onCloseTaskTab?(key: string): void;
  on_return_to_tab?(): void;
  onStopTask?(task: ManagedTask): void;
}

export function SessionSidebar({
  ordering: { order, move },
  list_ref,
  targets,
  hosts = [],
  host_colors = {},
  color_picker_disabled = false,
  on_host_color_change,
  connectableHostKeys,
  targetErrors,
  hostConnections,
  isHostPaused,
  attachmentStates,
  sessions,
  interactiveTasks = [],
  shellStates,
  session_layouts,
  selectedSessionKey,
  unseen_output_keys,
  openTabKeys,
  pinned_tab_keys,
  on_set_tab_pinned,
  loading,
  list_error,
  on_retry,
  creating,
  closingSessionKeys,
  closingTabKeys,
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
  can_rename,
  on_rename,
  folder_actions,
  onSelectTask,
  onCloseTaskTab,
  on_return_to_tab,
  onStopTask,
}: SessionSidebarProps) {
  const { t, locale, formatText } = useLocale();
  const rename_shortcut = useMenuShortcut(COMMAND_IDS.renameSession, "F2");
  const close_shortcut = useMenuShortcut(COMMAND_IDS.disconnect);
  const groupId = useId();
  const active_row = useRef<HTMLDivElement>(null);
  const [collapsedHosts, setCollapsedHosts] = useState(readCollapsedHosts);
  const [filteredCollapsed, setFilteredCollapsed] = useState<ReadonlySet<string>>(() => new Set());
  const [query, setQuery] = useState("");
  const [compact, setCompact] = useState(() => readPreference(compact_key) === "true");
  const filtering = !!query.trim();
  const compact_rows = compact && !filtering;
  // Share tab disambiguation, but compare all sessions on a host, even
  // those without open tabs. Search needs the full path for highlighting.
  const summaries = useMemo(() => {
    if (!compact_rows) return null;
    const rows = sessions.map((session) => {
      const key = sessionKey(session);
      const shell = shellStates.get(key);
      return { key, host_key: targetKey(session.target), directory: shell ? displayWorkingDirectory(shell) : null };
    });
    const labels = tabDirectoryLabels(rows);
    return new Map(rows.map((row, index) => [row.key, { folder: labels[index] }]));
  }, [compact_rows, sessions, shellStates]);
  const { task_sessions: taskSessions, groups: sessionGroups, selection } = useMemo(() => {
    const sidebar = buildSidebarSessions({
      targets, hosts, sessions, interactive_tasks: interactiveTasks, shell_states: shellStates, query, locale,
      selected_key: selectedSessionKey,
    });
    // Compare host names across the list, session names within each host.
    const ordered = orderedSidebarGroups(sidebar.groups, order);
    const host_names = ordered.map(({ target }) =>
      target.kind === "local" ? t("sidebar.local") : targetLabel(target, locale));
    const host_offsets = labelOffsets(host_names);
    const groups = ordered.map((group, index) => ({
      ...group,
      host_name: host_names[index],
      host_offset: host_offsets.get(host_names[index]),
      offsets: labelOffsets(group.sessions.map(({ name }) => name)),
    }));
    return { ...sidebar, groups };
  }, [targets, hosts, sessions, interactiveTasks, shellStates, query, locale, t, selectedSessionKey, order]);
  const reorder = useSidebarReorder(sessionGroups, move, filtering);
  const task_offsets = useMemo(() => labelOffsets(taskSessions.map(({ definition }) => definition.name)), [taskSessions]);
  const now_ms = useLastSeenClock(sessionGroups.some((group) => group.sessions.some((session) =>
    isObservationTime(session.last_seen_at_ms) && attachmentStates?.get(sessionKey(session))?.phase !== "attached",
  )));
  const collapsed = filtering ? filteredCollapsed : collapsedHosts;
  const host_keys = sessionGroups.filter((group) => group.sessions.length).map(({ target }) => targetKey(target));
  const can_collapse_all = host_keys.length > 1 && host_keys.some((key) => !collapsed.has(key));
  const can_expand_all = host_keys.length > 1 && host_keys.some((key) => collapsed.has(key));

  function setHostsCollapsed(keys: readonly string[], value: boolean) {
    const setCollapsed = filtering ? setFilteredCollapsed : setCollapsedHosts;
    setCollapsed((current) => withHostDisclosure(current, keys, value));
    if (!filtering) rememberHostDisclosure(keys, value);
  }

  function expandSelection() {
    const key = selection?.host_key;
    if (!key) return;
    const setCollapsed = filtering && !selection.filtered_out ? setFilteredCollapsed : setCollapsedHosts;
    setCollapsed((current) => withHostDisclosure(current, [key], false));
  }

  function tabProps(key: string): SessionTabProps {
    if (!openTabKeys.has(key)) return { tab_open: false };
    const pinned = pinned_tab_keys?.has(key) ?? false;
    const busy = closingTabKeys.has(key) || closingSessionKeys.has(key);
    return {
      tab_open: true,
      close_shortcut,
      pin_status: pinned ? t("tabs.pinned") : undefined,
      pin_action: on_set_tab_pinned && !busy ? {
        icon: "pin", title: t(pinned ? "tabs.unpin" : "tabs.pin"),
        run: () => on_set_tab_pinned(key, !pinned),
      } : undefined,
    };
  }

  return (
    <SessionListFrame
      reorder={reorder}
      list_ref={list_ref}
      selected_key={selectedSessionKey}
      on_return_to_tab={on_return_to_tab}
      reveal={selection && selectedSessionKey && !closingTabKeys.has(selectedSessionKey) && !closingSessionKeys.has(selectedSessionKey) ? {
        name: selection.name, clear_filter: selection.filtered_out, expand: expandSelection,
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
      actions={{
        creating, loading, new_shell: onNewShell, add_existing: onAddExisting, archives: on_archives,
        add_host: onAddHost, choose_host: onChooseHost, refresh: onRefresh,
        collapse_all: can_collapse_all ? () => setHostsCollapsed(host_keys, true) : undefined,
        expand_all: can_expand_all ? () => setHostsCollapsed(host_keys, false) : undefined,
      }}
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
            const tab_key = sidebarTaskKey(task);
            const closing = closingTabKeys.has(tab_key);
            // A replacement run must not inherit an open Stop menu.
            return <TaskSessionRow
              key={JSON.stringify([task.task_id, task.active_run?.run_id])}
              task={task}
              name_offset={task_offsets.get(task.definition.name)}
              tab_key={tab_key}
              compact={compact_rows && !closing}
              closing={closing}
              {...tabProps(tab_key)}
              selected={selectedSessionKey === tab_key}
              unseen={unseen_output_keys?.has(tab_key)}
              query={query}
              active_row={active_row}
              on_select={closing ? undefined : onSelectTask}
              on_close_tab={closing ? undefined : onCloseTaskTab}
              on_stop={closing ? undefined : onStopTask}
            />;
          })}
        </section>
      ) : null}
      {sessionGroups.map(({ target, host, sessions: groupSessions, host_name, host_offset, offsets }, index) => {
        const key = targetKey(target);
        const host_order = reorder.row(key, index, sessionGroups.length);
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
        const host_paused = isHostPaused?.(target) ?? !!connection?.manually_disconnected;
        const host_error = targetErrors.get(key);
        return (
          <section
            className="session-group host-group"
            {...host_order.attributes}
            key={key}
            aria-label={t("sidebar.host_sessions", { host: targetLabel(target, locale) })}
          >
            <HostHeader
              moves={host_order.moves}
              dragging={reorder.dragging}
              target={target}
              host_name={host_name}
              name_offset={host_offset}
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
              on_toggle={() => setHostsCollapsed([key], expanded)}
              on_color_change={(color) => on_host_color_change?.(host_id, color)}
              on_new_shell={onNewShell}
              on_add_existing={onAddExisting}
              on_connect={onConnectHost}
              on_disconnect={onDisconnectHost}
              on_forward={onPortForward}
              on_settings={onHostSettings}
            />
            {host_error ? <InlineFeedback action={{ label: t("sidebar.retry_host"), on_click: on_retry ?? onRefresh, disabled: loading }}>
              {t("sidebar.host_failed", { detail: formatText(host_error.message), cached: String(groupSessions.length > 0) })}
            </InlineFeedback> : null}
            {can_expand && <div className="host-group-children" id={childrenId} hidden={!expanded}>
              {groupSessions.map((session, row_index) => {
                const identity = sessionKey(session);
                return (
                  <SessionRow
                    key={identity}
                    reorder={reorder.row(identity, row_index, groupSessions.length)}
                    session_key={identity}
                    name_offset={offsets.get(session.name)}
                    summary={summaries?.get(identity)}
                    query={query}
                    active_row={expanded ? active_row : undefined}
                    session={session}
                    shell_state={shellStates.get(identity)}
                    layout={session_layouts?.get(identity)}
                    selected={identity === selectedSessionKey}
                    unseen_output={unseen_output_keys?.has(identity)}
                    closing={closingSessionKeys.has(identity)}
                    disconnecting={closingTabKeys.has(identity)}
                    {...tabProps(identity)}
                    host_paused={host_paused}
                    host_connectable={!!connectableHostKeys?.has(key)}
                    attachment={attachmentStates?.get(identity)}
                    now_ms={now_ms}
                    on_select={onSelect}
                    on_forget={onForget}
                    can_rename={can_rename}
                    on_rename={on_rename}
                    folder_actions={folder_actions}
                    rename_shortcut={rename_shortcut}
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
