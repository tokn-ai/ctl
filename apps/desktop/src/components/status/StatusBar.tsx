import { useLocale } from "../../features/i18n/LocaleContext";
import type { PaneStatus } from "../../features/terminal/useFocusedPane";
import type { AttachmentViewState } from "../../lib/types";
import type { ReactNode, Ref } from "react";
import { targetLabel } from "../../features/targets/targets";
import { ControlPopover, type ControlPopoverHandle } from "../ui/ControlPopover";
import { tabThroughControls } from "../ui/controlFocus";
import { DirectoryLabel } from "../ui/DirectoryLabel";
import { Icon } from "../ui/Icon";
import { TerminalStatistics } from "./TerminalStatistics";
import { SessionDetails } from "./SessionDetails";
import { createStatusGroups, type StatusField } from "./statusItems";
import { useStatusCopy, type CopyResult } from "./useStatusCopy";
import "./StatusBar.css";

function StatusFolder({ folder }: { folder: StatusField }) {
  const { t } = useLocale();
  const { copy, resultFor } = useStatusCopy();
  const label = <DirectoryLabel class_name="status-session-folder" directory={folder.value} />;
  if (!folder.raw) {
    return <span className="status-session-location"><Icon name="folder" size={15} />{label}</span>;
  }
  const result = resultFor(folder);
  const copied = result === "status.copied";
  return (
    <button type="button" className="status-session-location"
      aria-label={folder.copy_label} aria-description={folder.raw}
      title={`${folder.copy_label}\n${folder.raw}`}
      onMouseDown={(event) => {
        // A pointer copy should leave typing in the focused terminal.
        if (event.button === 0) event.preventDefault();
      }}
      onClick={() => void copy(folder)}>
      {copied ? <Icon name="check" class_name="status-folder-copied" size={15} /> : <>
        <Icon name="folder" class_name="status-folder-icon" size={15} />
        <Icon name="copy" class_name="status-folder-copy" size={15} />
      </>}
      {label}
      <span className="status-folder-feedback" aria-live="polite" data-copied={copied || undefined}>
        {result && t(result)}
      </span>
    </button>
  );
}

const folder_messages = {
  "status.copied": "status.folder_copied",
  "status.copy_failed": "status.folder_copy_failed",
  "session.clipboard_unavailable": "session.clipboard_unavailable",
} as const;

interface StatusBarProps {
  state: AttachmentViewState;
  secondary?: PaneStatus;
  focused_terminal_id?: string;
  details_ref?: Ref<ControlPopoverHandle>;
  on_resume?(): void;
  details_shortcut?: string;
  folder_copy_result?: CopyResult;
  children?: ReactNode;
  show_terminal?: boolean;
  context_label?: string;
  focus_session_name?: string;
  inert?: boolean;
}

export function StatusBar({
  state, secondary, focused_terminal_id, details_ref, details_shortcut, on_resume, children, folder_copy_result,
  show_terminal = true, context_label, focus_session_name, inert,
}: StatusBarProps) {
  const { t, locale } = useLocale();
  const groups = show_terminal ? createStatusGroups(state, locale, secondary) : null;
  const host = state.session ? targetLabel(state.session.target, locale) : t("status.no_session");
  const details_label = t("status.session_details");
  const details_title = details_shortcut
    ? t("tabs.switcher_shortcut", { title: details_label, shortcut: details_shortcut })
    : details_label;

  return (
    <footer className="status-bar" aria-label={t("status.workspace_status")} inert={inert}
      onKeyDown={(event) => {
        if (event.key === "Tab" && !event.defaultPrevented && !event.altKey && !event.metaKey && !event.ctrlKey) {
          tabThroughControls(event, "leave");
        }
      }}>
      <div className="status-context">
        <div className="status-session">
          {groups ? <ControlPopover ref={details_ref} label={details_label} title={`${details_title}\n${host}`}
            on_pointer_escape={on_resume}
            trigger_content={<>
              <span className={`connection-dot ${secondary?.phase ?? state.phase}`} aria-hidden="true" />
              <bdi>{host}</bdi>
              <Icon name="chevron_up" size={10} />
            </>}>
            <SessionDetails host={host} name={state.session?.name} groups={groups} />
          </ControlPopover> : <span className="status-item">{context_label ?? t("status.tasks")}</span>}
          {focus_session_name && <bdi className="status-session-name" title={focus_session_name}>{focus_session_name}</bdi>}
          {groups?.current_directory && (
            <StatusFolder key={JSON.stringify([state.attachment_id, focused_terminal_id])} folder={groups.current_directory} />
          )}
        </div>
        {groups?.current_size && (
          <span className="status-pane-size" title={groups.current_size.title}>
            {groups.current_size.label}
          </span>
        )}
      </div>
      <span className="status-menu-feedback" aria-live="polite" data-copied={folder_copy_result === "status.copied" || undefined}>
        {folder_copy_result && t(folder_messages[folder_copy_result])}
      </span>
      <div className="status-alerts" role="status">
        {groups?.alerts.map((item) => <span key={item.key} className={`status-item status-tone-${item.tone}`} title={item.title}>{item.label.toLocaleLowerCase(locale)}</span>)}
      </div>
      <TerminalStatistics session={show_terminal ? state.session : null} inert={inert} on_resume={on_resume} />
      {children}
    </footer>
  );
}
