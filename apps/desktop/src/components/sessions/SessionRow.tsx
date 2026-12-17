import type { RefObject } from "react";
import { attachmentPhaseLabel } from "../../features/attachment/attachmentState";
import { useLocale } from "../../features/i18n/LocaleContext";
import { translate, type Locale } from "../../features/i18n/messages";
import { isObservationTime, lastSeenAge } from "../../features/sessions/lastSeen";
import { hasKnownTerminalSize, sessionHasEnded, sessionNeedsConnection } from "../../features/sessions/sessionObservation";
import { commandBesideName, formatTerminalTitle } from "../../features/tabs/terminalTitle";
import type { TabDirectoryLabel } from "../../features/tabs/tabDirectories";
import { displayWorkingDirectory, runningActivity } from "../../lib/shellState";
import type { AttachmentViewState, SessionSummary, ShellStateSummary, ViewLayout } from "../../lib/types";
import { DirectoryLabel } from "../ui/DirectoryLabel";
import { SearchLabel } from "../ui/SearchLabel";
import { SessionIcon, sessionIconLabel } from "./SessionIcon";
import { SessionTabMarkers, type SessionTabProps } from "./SessionTabMarkers";
import { useActionMenu } from "../ui/useActionMenu";
import { SidebarMenu } from "./SidebarMenu";
import { useSessionRowFocus } from "./useSessionRowFocus";
import { closeOnMiddleClick } from "../tabs/closeOnMiddleClick";
import { useTabIndicator } from "../tabs/TabActivityIndicator";
import { matchesMenuShortcut } from "../ui/menuShortcut";
import type { MenuAction } from "../ui/ActionMenu";
import { preserveTerminalFocus } from "../ui/controlFocus";
import { moveActions, moveWithKeys, move_shortcuts, type SidebarOrderRow } from "./useSidebarReorder";

interface SessionRowProps extends SessionTabProps {
  reorder: SidebarOrderRow;
  session: SessionSummary;
  session_key: string;
  name_offset?: number;
  summary?: { folder: TabDirectoryLabel | null };
  query: string;
  shell_state?: ShellStateSummary | null;
  layout?: ViewLayout;
  selected: boolean;
  unseen_output?: boolean;
  closing: boolean;
  disconnecting: boolean;
  host_paused: boolean;
  host_connectable: boolean;
  attachment?: AttachmentViewState;
  now_ms: number;
  active_row?: RefObject<HTMLDivElement | null>;
  on_select(session: SessionSummary): void;
  on_forget(session: SessionSummary): void;
  can_rename(key: string): boolean;
  on_rename(session: SessionSummary): void;
  folder_actions?(session: SessionSummary): MenuAction[];
  rename_shortcut?: MenuAction["shortcut"];
  on_disconnect(session: SessionSummary): void;
  on_close(session: SessionSummary): void;
}

function sidebarTitle(
  session: SessionSummary,
  shell_state: ShellStateSummary | null,
  locale: Locale,
) {
  const title = formatTerminalTitle(session, shell_state);
  const directory = shell_state ? displayWorkingDirectory(shell_state) : null;
  const command = runningActivity(shell_state);
  const command_is_directory = command && (command === directory || command === shell_state?.cwd);
  const full_title = directory ? title.text : title.command ?? translate(locale, "sidebar.shell");
  return {
    full_title: command_is_directory && directory ? directory : full_title,
    show_name: session.name !== full_title && session.name !== command && session.name !== directory,
    activity: commandBesideName(session.name, command_is_directory ? null : command),
    directory: directory !== session.name ? directory : null,
  };
}

export function SessionRow({
  reorder,
  session,
  session_key,
  name_offset,
  summary,
  query,
  shell_state = null,
  layout,
  selected,
  unseen_output,
  closing,
  disconnecting,
  tab_open,
  close_shortcut,
  pin_status,
  pin_action,
  host_paused,
  host_connectable,
  attachment,
  now_ms,
  active_row,
  on_select,
  on_forget,
  can_rename,
  on_rename,
  folder_actions,
  rename_shortcut,
  on_disconnect,
  on_close,
}: SessionRowProps) {
  const { t, locale, formatText } = useLocale();
  const row_button = useSessionRowFocus();
  const menu_label = t("sidebar.session_actions", { name: session.name });
  const busy = closing || disconnecting;
  const { label: output_hint, metric, marker } = useTabIndicator(tab_open && !busy ? session_key : undefined, unseen_output);
  const menu = useActionMenu(busy);
  const ended = sessionHasEnded(session);
  const { full_title, show_name, activity, directory } = sidebarTitle(session, shell_state, locale);
  const saved = session.status === "unknown" && (!attachment || attachment.phase === "idle");
  const attached = attachment?.phase === "attached";
  const last_running = !attachment && session.status === "running";
  const compact = !!summary && !attachment?.message && !closing && !disconnecting &&
    (attached || saved || last_running);
  const saved_hint = saved ? t("sidebar.saved_hint") : null;
  const observed_status = t(`sidebar.observed_${session.status}`);
  const reconnect_failed = attachment?.phase === "error" && attachment.error_code === "automatic_reconnect_timeout";
  const status = closing ? t("sidebar.terminating") : disconnecting ? t("sidebar.closing_tab")
    : ended ? observed_status
    : saved ? t("tabs.status_saved")
    : reconnect_failed ? t("sidebar.reconnect_failed")
    : attachment ? attachmentPhaseLabel(attachment.phase, locale)
    : session.status === "running" ? t("sidebar.last_running") : observed_status;
  const status_kind = ended ? session.status : attachment?.phase ?? (session.status === "running" ? "unknown" : session.status);
  const age = attached || busy ? null : lastSeenAge(session.last_seen_at_ms, now_ms, locale);
  const label = compact ? summary.folder : null;
  const folder = directory && label?.suffix !== session.name && (
    <DirectoryLabel class_name="session-directory" directory={directory} query={query}
      distinct_suffix={label?.suffix} keep_start={label?.keep_start} />
  );
  const folder_first = !!folder && (saved || attached || last_running);
  const status_in_description = folder && (last_running || (saved && age !== null));
  const show_status = compact ? !folder && age === null : busy || !status_in_description;
  const observed_at = age !== null && isObservationTime(session.last_seen_at_ms)
    ? new Date(session.last_seen_at_ms).toISOString() : null;
  const observation_title = observed_at ? t("sidebar.observed_at", { time: observed_at }) : undefined;
  const dimensions = attached || hasKnownTerminalSize(session)
    ? ` · ${session.terminal_size.columns}×${session.terminal_size.rows}`
    : "";
  const tab_status = tab_open && !busy ? t("sidebar.tab_open") : undefined;
  const close_hint = tab_open && !busy ? t("sidebar.middle_click_close") : undefined;
  const details_title = [
    compact ? directory : null,
    saved ? `${status}${dimensions}` : t("sidebar.observed_status", {
      name: session.name, status, dimensions, observed: observed_status,
    }),
    saved_hint,
    attachment?.message ? formatText(attachment.message) : null,
    observation_title,
    output_hint,
    tab_status,
    pin_status,
    close_hint,
  ].filter(Boolean).join("\n");
  const description = [
    sessionIconLabel(shell_state?.shell_type, layout, locale), status, tab_status, pin_status,
    output_hint, saved_hint, observation_title,
  ].filter(Boolean).join(" · ");

  function sessionActions(): MenuAction[] {
    const actions: MenuAction[] = [];
    const needs_connection = sessionNeedsConnection(session, host_paused);
    const open_offline = host_paused || (needs_connection && !host_connectable);
    if (tab_open) {
      actions.push({
        icon: "close", title: t("shell.close_tab"), shortcut: close_shortcut, detail: t("tabs.close_session_detail"),
        run: () => {
          // The menu button becomes disabled during close. The session stays.
          row_button.current?.focus({ preventScroll: true });
          on_disconnect(session);
        },
      });
      if (pin_action) actions.push(pin_action);
    } else if (!ended) {
      actions.push({
        icon: "terminal", title: t("sidebar.open_tab"),
        detail: t(open_offline ? "sidebar.open_tab_offline_hint" : "sidebar.open_tab_hint"),
        run: () => on_select(session),
      });
    }
    if (!ended) {
      actions.push({
        icon: "edit", title: t("session.rename_menu"),
        detail: t(needs_connection ? "session.connect_host_first" : "sidebar.rename_session_hint"),
        shortcut: rename_shortcut, disabled: needs_connection || !can_rename(session_key), run: () => on_rename(session),
      });
    }
    actions.push(...(folder_actions?.(session) ?? []));
    actions.push(...moveActions(t, reorder.moves));
    actions.push({
      icon: "minus", title: t("sidebar.remove_session"),
      detail: t(ended ? "sidebar.remove_ended_hint" : "sidebar.remove_session_hint"),
      run: () => on_forget(session),
    });
    if (!ended) {
      actions.push({
        icon: "stop", title: t("sidebar.terminate_session"),
        detail: t(needs_connection ? "session.connect_host_first" : "sidebar.terminate_session_hint"),
        danger: true, disabled: needs_connection, run: () => on_close(session),
      });
    }
    return actions;
  }

  return (
    <div
      className={`session-row ${selected ? "active" : ""}`}
      {...reorder.attributes}
      data-rename-key={busy ? "" : session_key}
      data-close-tab-key={tab_open && !busy ? session_key : ""}
      data-compact={compact ? (attached ? "attached" : "observed") : undefined}
      data-tab-open={tab_open || undefined}
      data-unseen-output={unseen_output || undefined}
      ref={selected ? active_row : undefined}
    >
      <button
        {...menu.context_actions}
        {...closeOnMiddleClick(tab_open && !busy ? () => on_disconnect(session) : undefined)}
        onMouseDownCapture={reorder.moves ? preserveTerminalFocus : undefined}
        className="session-select"
        ref={row_button}
        data-search-key={session_key}
        type="button"
        onKeyDown={(event) => {
          menu.context_actions.onKeyDown(event);
          if (!busy) moveWithKeys(event, reorder.moves);
          if (busy || !matchesMenuShortcut(event, rename_shortcut) || !can_rename(session_key)) return;
          event.preventDefault();
          event.stopPropagation();
          on_rename(session);
        }}
        onClick={() => {
          menu.dismiss();
          if (!busy) on_select(session);
        }}
        disabled={closing}
        aria-disabled={disconnecting || undefined}
        aria-busy={busy || undefined}
        aria-keyshortcuts={busy ? undefined : reorder.moves ? move_shortcuts : "Shift+F10"}
        aria-current={selected ? "true" : undefined}
        aria-label={t("sidebar.session_label", { title: full_title, name: session.name })}
        aria-description={description}
        title={[show_name && session.name, full_title, output_hint, busy ? status : tab_status, pin_status, close_hint].filter(Boolean).join("\n")}
      >
        <span aria-label={status} title={details_title}>
          {metric && layout?.kind !== "split" ? metric :
            <SessionIcon shell_type={shell_state?.shell_type} layout={layout} class_name="session-icon" />}
        </span>
        <span className="session-copy">
          <span className="session-title">
            <strong><SearchLabel text={session.name} offset={name_offset} query={query} /></strong>
            {activity ? <span className="session-activity">
              {!activity.arguments_only && <span aria-hidden="true">· </span>}
              <SearchLabel text={activity.text} query={query} />
            </span> : null}
          </span>
          <small className="session-details" title={details_title} data-folder-first={folder_first || undefined}>
            {folder_first && folder}
            {show_status && <span className="session-detail-label">
              <span className="session-status" data-status={busy ? undefined : status_kind}>{status}</span>
            </span>}
            {!folder_first && folder}
            {age !== null && (!compact || !folder) ? <span className="session-age">
              <time dateTime={observed_at ?? undefined} title={observation_title}>{age}</time>
            </span> : null}
          </small>
        </span>
        <SessionTabMarkers pinned={!!pin_status} unseen={unseen_output} marker={marker} />
      </button>
      <div className="session-actions">
        <SidebarMenu menu={menu} label={menu_label} actions={sessionActions} />
      </div>
    </div>
  );
}
