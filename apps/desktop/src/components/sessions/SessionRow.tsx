import { useCallback, useId, useRef, useState, type KeyboardEvent, type MouseEvent, type RefObject } from "react";
import { attachmentPhaseLabel } from "../../features/attachment/attachmentState";
import { useLocale } from "../../features/i18n/LocaleContext";
import { translate, type Locale } from "../../features/i18n/messages";
import { isObservationTime, lastSeenAge } from "../../features/sessions/lastSeen";
import { hasKnownTerminalSize } from "../../features/sessions/sessionObservation";
import { commandBesideName, formatTerminalTitle } from "../../features/tabs/terminalTitle";
import type { TabDirectoryLabel } from "../../features/tabs/tabDirectories";
import { displayWorkingDirectory } from "../../lib/shellState";
import type { AttachmentViewState, SessionSummary, ShellStateSummary, ViewLayout } from "../../lib/types";
import { Icon } from "../ui/Icon";
import { DirectoryLabel } from "../ui/DirectoryLabel";
import { SearchLabel } from "../ui/SearchLabel";
import { SessionIcon, sessionIconLabel } from "./SessionIcon";
import { SessionMenu } from "./SessionMenu";

interface SessionRowProps {
  session: SessionSummary;
  session_key: string;
  summary?: { folder: TabDirectoryLabel | null };
  query: string;
  shell_state?: ShellStateSummary | null;
  layout?: ViewLayout;
  selected: boolean;
  unseen_output?: boolean;
  closing: boolean;
  disconnecting: boolean;
  tab_open: boolean;
  attachment?: AttachmentViewState;
  now_ms: number;
  active_row?: RefObject<HTMLDivElement | null>;
  on_select(session: SessionSummary): void;
  on_forget(session: SessionSummary): void;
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
  const command = shell_state?.prompt_phase === "running" ? shell_state.running_command?.trim() : null;
  const command_is_directory = command && (command === directory || command === shell_state?.cwd);
  const full_title = shell_state?.cwd ? title.text : title.command ?? translate(locale, "sidebar.shell");
  return {
    full_title: command_is_directory && directory ? directory : full_title,
    activity: commandBesideName(session.name, command_is_directory ? null : command ?? null),
    directory: directory !== session.name ? directory : null,
  };
}

export function SessionRow({
  session,
  session_key,
  summary,
  query,
  shell_state = null,
  layout,
  selected,
  unseen_output,
  closing,
  disconnecting,
  tab_open,
  attachment,
  now_ms,
  active_row,
  on_select,
  on_forget,
  on_disconnect,
  on_close,
}: SessionRowProps) {
  const { t, locale, formatText } = useLocale();
  const menu_id = useId();
  const row_button = useRef<HTMLButtonElement>(null);
  const menu_label = t("sidebar.session_actions", { name: session.name });
  const busy = closing || disconnecting;
  const [trigger, setTrigger] = useState<HTMLButtonElement | null>(null);
  const dismiss = useCallback(() => setTrigger(null), []);
  const context_actions = {
    onContextMenu(event: MouseEvent<HTMLButtonElement>) {
      event.preventDefault();
      if (!busy) setTrigger(event.currentTarget);
    },
    onKeyDown(event: KeyboardEvent<HTMLButtonElement>) {
      if (event.nativeEvent.isComposing || event.defaultPrevented) return;
      if (event.key === "ContextMenu" || (event.shiftKey && event.key === "F10")) {
        event.preventDefault();
        event.stopPropagation();
        if (!busy) setTrigger(event.currentTarget);
      }
    },
  };
  const { full_title, activity, directory } = sidebarTitle(session, shell_state, locale);
  const saved = session.status === "unknown" && (!attachment || attachment.phase === "idle");
  const attached = attachment?.phase === "attached";
  const compact = !!summary && !attachment?.message && !closing && !disconnecting &&
    (attached || saved || (!attachment && session.status === "running"));
  const saved_hint = saved ? t("sidebar.saved_hint") : null;
  const observed_status = t(`sidebar.observed_${session.status}`);
  const reconnect_failed = attachment?.phase === "error" && attachment.error_code === "automatic_reconnect_timeout";
  const status = saved ? t("tabs.status_saved")
    : reconnect_failed ? t("sidebar.reconnect_failed")
    : attachment ? attachmentPhaseLabel(attachment.phase, locale)
    : session.status === "running" ? t("sidebar.last_running") : observed_status;
  const status_kind = attachment?.phase ?? (session.status === "running" ? "unknown" : session.status);
  const age = attached ? null : lastSeenAge(session.last_seen_at_ms, now_ms, locale);
  const label = compact ? summary.folder : null;
  const folder = directory && label?.suffix !== session.name && (
    <DirectoryLabel class_name="session-directory" directory={directory} query={query}
      distinct_suffix={label?.suffix} keep_start={label?.keep_start} />
  );
  const folder_first = !!folder && (saved || attached);
  const show_status = compact ? !folder && age === null : !folder || !saved || age === null;
  const observed_at = age !== null && isObservationTime(session.last_seen_at_ms)
    ? new Date(session.last_seen_at_ms).toISOString() : null;
  const observation_title = observed_at ? t("sidebar.observed_at", { time: observed_at }) : undefined;
  const dimensions = attached || hasKnownTerminalSize(session)
    ? ` · ${session.terminal_size.columns}×${session.terminal_size.rows}`
    : "";
  const output_hint = unseen_output ? t("tabs.unseen_output") : undefined;
  const details_title = [
    compact ? directory : null,
    saved ? `${status}${dimensions}` : t("sidebar.observed_status", {
      name: session.name, status, dimensions, observed: observed_status,
    }),
    saved_hint,
    attachment?.message ? formatText(attachment.message) : null,
    observation_title,
    output_hint,
  ].filter(Boolean).join("\n");
  const description = [
    sessionIconLabel(shell_state?.shell_type, layout, locale), status, output_hint, saved_hint, observation_title,
  ].filter(Boolean).join(" · ");

  return (
    <div
      className={`session-row ${selected ? "active" : ""}`}
      data-compact={compact ? (attached ? "attached" : "observed") : undefined}
      data-unseen-output={unseen_output || undefined}
      ref={selected ? active_row : undefined}
    >
      <button
        {...context_actions}
        className="session-select"
        ref={row_button}
        data-search-key={session_key}
        type="button"
        onClick={() => {
          dismiss();
          if (!busy) on_select(session);
        }}
        disabled={closing}
        aria-disabled={disconnecting || undefined}
        aria-keyshortcuts="Shift+F10"
        aria-current={selected ? "true" : undefined}
        aria-label={t("sidebar.session_label", { title: full_title, name: session.name })}
        aria-description={description}
        title={[full_title, output_hint].filter(Boolean).join("\n")}
      >
        <span aria-label={status} title={details_title}>
          <SessionIcon shell_type={shell_state?.shell_type} layout={layout} class_name="session-icon" />
        </span>
        <span className="session-copy">
          <span className="session-title">
            <strong><SearchLabel text={session.name} query={query} /></strong>
            {activity ? <span className="session-activity">
              {!activity.arguments_only && <span aria-hidden="true">· </span>}
              <SearchLabel text={activity.text} query={query} />
            </span> : null}
          </span>
          <small className="session-details" title={details_title} data-folder-first={folder_first || undefined}>
            {folder_first && folder}
            {show_status && <span className="session-detail-label">
              <span className="session-status" data-status={status_kind}>{status}</span>
            </span>}
            {!folder_first && folder}
            {age !== null && (!compact || !folder) ? <span className="session-age">
              <time dateTime={observed_at ?? undefined} title={observation_title}>{age}</time>
            </span> : null}
          </small>
        </span>
      </button>
      <div className="session-actions">
        <button
          {...context_actions}
          className="session-action session-menu-trigger"
          type="button"
          aria-label={menu_label}
          title={menu_label}
          aria-haspopup="menu"
          aria-controls={trigger ? menu_id : undefined}
          aria-expanded={!!trigger}
          onClick={(event) => setTrigger(trigger ? null : event.currentTarget)}
          disabled={busy}
        >
          <Icon name="more" />
        </button>
      </div>
      {trigger && <SessionMenu id={menu_id} label={menu_label} trigger={trigger} on_close={dismiss}
        tab_open={tab_open}
        on_tab={() => {
          if (!tab_open) return on_select(session);
          // The menu button becomes disabled during close. The session stays.
          row_button.current?.focus({ preventScroll: true });
          on_disconnect(session);
        }}
        on_remove={() => on_forget(session)} on_terminate={() => on_close(session)} />}
    </div>
  );
}
