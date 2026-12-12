import { useLocale } from "../../features/i18n/LocaleContext";
import type { PaneStatus } from "../../features/terminal/useFocusedPane";
import type { AttachmentViewState } from "../../lib/types";
import type { ReactNode, Ref } from "react";
import { targetLabel } from "../../features/targets/targets";
import { ControlPopover, type ControlPopoverHandle } from "../ui/ControlPopover";
import { DirectoryLabel } from "../ui/DirectoryLabel";
import { Icon } from "../ui/Icon";
import { TerminalStatistics } from "./TerminalStatistics";
import { SessionDetails } from "./SessionDetails";
import { createStatusGroups } from "./statusItems";
import "./StatusBar.css";

interface StatusBarProps {
  state: AttachmentViewState;
  secondary?: PaneStatus;
  details_ref?: Ref<ControlPopoverHandle>;
  details_shortcut?: string;
  children?: ReactNode;
  show_terminal?: boolean;
  context_label?: string;
  focus_session_name?: string;
  inert?: boolean;
}

export function StatusBar({
  state, secondary, details_ref, details_shortcut, children, show_terminal = true, context_label, focus_session_name, inert,
}: StatusBarProps) {
  const { t, locale } = useLocale();
  const groups = show_terminal ? createStatusGroups(state, locale, secondary) : null;
  const host = state.session ? targetLabel(state.session.target, locale) : t("status.no_session");
  const details_label = t("status.session_details");
  const details_title = details_shortcut
    ? t("tabs.switcher_shortcut", { title: details_label, shortcut: details_shortcut })
    : details_label;

  return (
    <footer className="status-bar" aria-label={t("status.workspace_status")} inert={inert}>
      <div className="status-context">
        <div className="status-session">
          {groups ? <ControlPopover ref={details_ref} label={details_label} title={`${details_title}\n${host}`}
            trigger_content={<>
              <span className={`connection-dot ${secondary?.phase ?? state.phase}`} aria-hidden="true" />
              <bdi>{host}</bdi>
              <Icon name="chevron_up" size={10} />
            </>}>
            <SessionDetails host={host} name={state.session?.name} groups={groups} />
          </ControlPopover> : <span className="status-item">{context_label ?? t("status.tasks")}</span>}
          {focus_session_name && <bdi className="status-session-name" title={focus_session_name}>{focus_session_name}</bdi>}
          {groups?.current_directory && (
            <span className="status-session-location">
              <Icon name="folder" size={15} />
              <DirectoryLabel class_name="status-session-folder" directory={groups.current_directory} />
            </span>
          )}
        </div>
        {groups?.current_size && (
          <span className="status-pane-size" title={groups.current_size.title}>
            {groups.current_size.label}
          </span>
        )}
      </div>
      <div className="status-alerts" role="status">
        {groups?.alerts.map((item) => <span key={item.key} className={`status-item status-tone-${item.tone}`} title={item.title}>{item.label.toLocaleLowerCase(locale)}</span>)}
      </div>
      <TerminalStatistics session={show_terminal ? state.session : null} inert={inert} />
      {children}
    </footer>
  );
}
