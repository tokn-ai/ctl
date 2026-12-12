import { useLocale } from "../../features/i18n/LocaleContext";
import type { PaneStatus } from "../../features/terminal/useFocusedPane";
import type { AttachmentViewState } from "../../lib/types";
import type { ReactNode } from "react";
import { targetLabel } from "../../features/targets/targets";
import { ControlPopover } from "../ui/ControlPopover";
import { TerminalStatistics } from "./TerminalStatistics";
import { SessionDetails } from "./SessionDetails";
import { createStatusGroups } from "./statusItems";

interface StatusBarProps {
  state: AttachmentViewState;
  secondary?: PaneStatus;
  children?: ReactNode;
  show_terminal?: boolean;
  context_label?: string;
  session_name?: string;
  inert?: boolean;
}

export function StatusBar({ state, secondary, children, show_terminal = true, context_label, session_name, inert }: StatusBarProps) {
  const { t, locale } = useLocale();
  const groups = show_terminal ? createStatusGroups(state, locale, secondary) : null;
  const host = state.session ? targetLabel(state.session.target, locale) : t("status.no_session");

  return (
    <footer className="status-bar" aria-label={t("status.workspace_status")} inert={inert}>
      <div className="status-session">
        {groups ? <ControlPopover label={t("status.session_details")} trigger_content={<>
          <span className={`connection-dot ${secondary?.phase ?? state.phase}`} aria-hidden="true" /><bdi title={host}>{host}</bdi>
        </>}>
          <SessionDetails host={host} name={state.session?.name} groups={groups} />
        </ControlPopover> : <span className="status-item">{context_label ?? t("status.tasks")}</span>}
        {session_name && <bdi className="status-session-name" title={session_name}>{session_name}</bdi>}
      </div>
      <div className="status-alerts" role="status">
        {groups?.alerts.map((item) => <span key={item.key} className={`status-item status-tone-${item.tone}`} title={item.title}>{item.label.toLocaleLowerCase(locale)}</span>)}
      </div>
      <TerminalStatistics session={show_terminal ? state.session : null} inert={inert} />
      {children}
    </footer>
  );
}
