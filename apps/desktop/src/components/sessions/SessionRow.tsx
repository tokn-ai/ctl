import type { RefObject } from "react";
import { attachmentPhaseLabel } from "../../features/attachment/attachmentState";
import { useLocale } from "../../features/i18n/LocaleContext";
import { translate, type Locale } from "../../features/i18n/messages";
import { isObservationTime, lastSeenAge } from "../../features/sessions/lastSeen";
import { hasKnownTerminalSize } from "../../features/sessions/sessionObservation";
import { commandBesideName, formatTerminalTitle } from "../../features/tabs/terminalTitle";
import { displayWorkingDirectory } from "../../lib/shellState";
import type { AttachmentViewState, SessionSummary, ShellStateSummary, ViewLayout } from "../../lib/types";
import { Icon } from "../ui/Icon";
import { DirectoryLabel } from "../ui/DirectoryLabel";
import { SearchLabel } from "../ui/SearchLabel";
import { SessionIcon, sessionIconLabel } from "./SessionIcon";

interface SessionRowProps {
  session: SessionSummary;
  query: string;
  shell_state?: ShellStateSummary | null;
  layout?: ViewLayout;
  selected: boolean;
  unseen_output?: boolean;
  closing: boolean;
  disconnecting: boolean;
  can_disconnect: boolean;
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
  query,
  shell_state = null,
  layout,
  selected,
  unseen_output,
  closing,
  disconnecting,
  can_disconnect,
  attachment,
  now_ms,
  active_row,
  on_select,
  on_forget,
  on_disconnect,
  on_close,
}: SessionRowProps) {
  const { t, locale, formatText } = useLocale();
  const { full_title, activity, directory } = sidebarTitle(session, shell_state, locale);
  const saved = session.status === "unknown" && (!attachment || attachment.phase === "idle");
  const saved_hint = saved ? t("sidebar.saved_hint") : null;
  const observed_status = t(`sidebar.observed_${session.status}`);
  const reconnect_failed = attachment?.phase === "error" && attachment.error_code === "automatic_reconnect_timeout";
  const status = saved ? t("tabs.status_saved")
    : reconnect_failed ? t("sidebar.reconnect_failed")
    : attachment ? attachmentPhaseLabel(attachment.phase, locale)
    : session.status === "running" ? t("sidebar.last_running") : observed_status;
  const status_kind = attachment?.phase ?? (session.status === "running" ? "unknown" : session.status);
  const age = attachment?.phase === "attached" ? null : lastSeenAge(session.last_seen_at_ms, now_ms, locale);
  const folder = directory && <DirectoryLabel class_name="session-directory" directory={directory} query={query} />;
  const folder_first = !!folder && (saved || attachment?.phase === "attached");
  const show_status = !folder || !saved || age === null;
  const observed_at = age !== null && isObservationTime(session.last_seen_at_ms)
    ? new Date(session.last_seen_at_ms).toISOString() : null;
  const observation_title = observed_at ? t("sidebar.observed_at", { time: observed_at }) : undefined;
  const dimensions = attachment?.phase === "attached" || hasKnownTerminalSize(session)
    ? ` · ${session.terminal_size.columns}×${session.terminal_size.rows}`
    : "";
  const output_hint = unseen_output ? t("tabs.unseen_output") : undefined;
  const details_title = [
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
      data-unseen-output={unseen_output || undefined}
      ref={selected ? active_row : undefined}
    >
      <button
        className="session-select"
        type="button"
        onClick={() => on_select(session)}
        disabled={closing}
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
            {age !== null ? <span className="session-age">
              <time dateTime={observed_at ?? undefined} title={observation_title}>{age}</time>
            </span> : null}
          </small>
        </span>
      </button>
      <div className="session-actions">
        <button
          className="session-action"
          type="button"
          onClick={() => on_forget(session)}
          disabled={closing || disconnecting}
          aria-label={t("sidebar.forget_session", { name: session.name })}
          title={t("sidebar.forget_hint")}
        >
          <Icon name="minus" size={14} />
        </button>
        {can_disconnect ? (
          <button
            className="session-action"
            type="button"
            onClick={() => on_disconnect(session)}
            disabled={disconnecting || closing}
            aria-label={t("sidebar.disconnect_session", { name: session.name })}
            title={t("sidebar.disconnect_session_hint")}
          >
            {disconnecting ? (
              <span aria-hidden="true">…</span>
            ) : (
              <Icon name="unplug" size={14} />
            )}
          </button>
        ) : null}
        <button
          className="session-action session-close"
          type="button"
          onClick={() => on_close(session)}
          disabled={closing || disconnecting}
          aria-label={t("sidebar.terminate_session", { name: session.name })}
          title={t("sidebar.terminate_session_hint")}
        >
          {closing ? (
            <span aria-hidden="true">…</span>
          ) : (
            <Icon name="stop" size={14} />
          )}
        </button>
      </div>
    </div>
  );
}
