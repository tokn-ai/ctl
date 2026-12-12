import { useLocale } from "../../features/i18n/LocaleContext";
import type { CSSProperties, KeyboardEvent, ReactNode } from "react";
import type { AttachmentViewState, SessionSummary, ShellStateSummary, TaskRun, ViewLayout } from "../../lib/types";
import { terminalTabStatus } from "../../features/tabs/terminalTabStatus";
import { formatTerminalTitle } from "../../features/tabs/terminalTitle";
import { sessionKey, targetKey, targetLabel } from "../../features/targets/targets";
import { hostColor, hostIdColor } from "../../features/workspace/hostColor";
import { SessionIcon, sessionIconLabel } from "../sessions/SessionIcon";
import { Icon } from "../ui/Icon";
import "./TerminalTabs.css";

export interface ExtraTab {
  tab_key: string;
  title: string;
  host: string;
  host_id?: string;
  status: TaskRun["state"];
}

interface TerminalTabsProps {
  leading_actions?: ReactNode;
  trailing_actions?: ReactNode;
  extra_tabs?: ExtraTab[];
  tab_order?: string[];
  on_select_extra?(key: string): void;
  on_close_extra?(key: string): void;
  tabs: readonly SessionSummary[];
  attachment_states: ReadonlyMap<string, AttachmentViewState>;
  shellStates: ReadonlyMap<string, ShellStateSummary>;
  session_layouts?: ReadonlyMap<string, ViewLayout>;
  host_colors?: Readonly<Record<string, string>>;
  activeSessionKey: string | null;
  canCreate: boolean;
  onSelect(session: SessionSummary): void;
  onClose(session: SessionSummary): void;
  onCreate(): void;
}

interface WorkspaceTabProps {
  active: boolean;
  title: string;
  host: string;
  host_label?: string;
  host_color: string;
  status_label: string;
  attachment_status?: ReturnType<typeof terminalTabStatus>["kind"];
  description?: string;
  close_label: string;
  close_hint: string;
  icon: ReactNode;
  children: ReactNode;
  on_select(): void;
  on_close(): void;
}

function WorkspaceTab({
  active, title, host, host_label, host_color, status_label, attachment_status, description,
  close_label, close_hint, icon, children,
  on_select, on_close,
}: WorkspaceTabProps) {
  const { t } = useLocale();
  return (
    <div
      className={`terminal-tab ${active ? "active" : ""}`}
      style={{ "--host-color": host_color } as CSSProperties}
    >
      <button
        className="terminal-tab-select"
        type="button"
        role="tab"
        aria-selected={active}
        aria-label={t("tabs.select_label", { title: title, host: host })}
        aria-description={description ? `${description} · ${status_label}` : status_label}
        data-attachment-status={attachment_status}
        title={t("tabs.title", { title: title, host: host })}
        onClick={on_select}
      >
        {icon}
        <span className="terminal-tab-copy">
          <span className="terminal-tab-title">{children}</span>
          <span className="terminal-tab-detail">
            <span className="terminal-tab-host">{host_label ?? host}</span>
            <span aria-hidden="true">·</span>
            <span className="terminal-tab-status">{status_label}</span>
          </span>
        </span>
      </button>
      <button
        className="terminal-tab-close"
        type="button"
        aria-label={close_label}
        title={close_hint}
        onClick={on_close}
      >
        <Icon name="close" size={14} />
      </button>
    </div>
  );
}

function navigateTabs(event: KeyboardEvent<HTMLDivElement>) {
  if (!["ArrowLeft", "ArrowRight", "Home", "End"].includes(event.key)) return;
  const buttons = Array.from(
    event.currentTarget.querySelectorAll<HTMLButtonElement>('[role="tab"]'),
  );
  const position = buttons.indexOf(event.target as HTMLButtonElement);
  if (position < 0) return;
  event.preventDefault();
  const index = event.key === "Home"
    ? 0
    : event.key === "End"
      ? buttons.length - 1
      : (position + (event.key === "ArrowRight" ? 1 : -1) + buttons.length) % buttons.length;
  buttons[index]?.focus();
  buttons[index]?.click();
}

export function TerminalTabs({
  leading_actions,
  trailing_actions,
  extra_tabs = [],
  tab_order = [],
  on_select_extra,
  on_close_extra,
  tabs,
  attachment_states,
  shellStates,
  session_layouts,
  host_colors = {},
  activeSessionKey,
  canCreate,
  onSelect,
  onClose,
  onCreate,
}: TerminalTabsProps) {
  const { t, locale } = useLocale();
  const terminalNodes = tabs.map((tab) => {
    const key = sessionKey(tab);
    const host_id = tab.target.kind === "local" ? "local" : tab.target.host_id ?? targetKey(tab.target);
    const shell_state = shellStates.get(key);
    const layout = session_layouts?.get(key);
    const title = formatTerminalTitle(tab, shell_state ?? null);
    const status = terminalTabStatus(tab, attachment_states.get(key));
    return {
      tab_key: key,
      node: (
        <WorkspaceTab
          key={key}
          active={key === activeSessionKey}
          title={title.text}
          host={targetLabel(tab.target, locale)}
          host_label={tab.target.kind === "local" ? t("shell.local") : undefined}
          host_color={hostColor(tab.target, host_colors[host_id])}
          status_label={t(status.label_id)}
          attachment_status={status.kind}
          description={sessionIconLabel(shell_state?.shell_type, layout, locale)}
          close_label={t("tabs.close", { name: tab.name })}
          close_hint={t("tabs.close_session_hint")}
          icon={(
            <SessionIcon
              shell_type={shell_state?.shell_type}
              layout={layout}
              class_name="tab-icon"
            />
          )}
          on_select={() => onSelect(tab)}
          on_close={() => onClose(tab)}
        >
          <span className="terminal-tab-path"><bdi dir="ltr">{title.path}</bdi></span>
          {title.command ? (
            <>
              <span className="terminal-tab-separator" aria-hidden="true">—</span>
              <span className="terminal-tab-command">{title.command}</span>
            </>
          ) : null}
        </WorkspaceTab>
      ),
    };
  });
  const extraNodes = extra_tabs.map((tab) => {
    const host_id = tab.host_id ?? (tab.host.toLowerCase() === "local" ? "local" : tab.host);
    return {
      tab_key: tab.tab_key,
      node: (
        <WorkspaceTab
          key={tab.tab_key}
          active={tab.tab_key === activeSessionKey}
          title={tab.title}
          host={tab.host}
          host_color={hostIdColor(host_id, host_colors[host_id])}
          status_label={t(`tasks.state_${tab.status}`)}
          close_label={t("tabs.close", { name: tab.title })}
          close_hint={t("tabs.close_task_hint")}
          icon={<span className={`task-state-dot ${tab.status}`} aria-hidden="true" />}
          on_select={() => on_select_extra?.(tab.tab_key)}
          on_close={() => on_close_extra?.(tab.tab_key)}
        >
          <span className="terminal-tab-command">{tab.title}</span>
        </WorkspaceTab>
      ),
    };
  });
  const nodes = [...terminalNodes, ...extraNodes].sort((a, b) => {
    const first = tab_order.indexOf(a.tab_key);
    const second = tab_order.indexOf(b.tab_key);
    return (first < 0 ? Infinity : first) - (second < 0 ? Infinity : second);
  });
  return (
    <nav className="terminal-tabs" aria-label={t("tabs.workspace_tabs")}>
      {leading_actions}
      <div className="terminal-tab-list" role="tablist" onKeyDown={navigateTabs}>
        {nodes.map((item) => item.node)}
      </div>
      <button
        className="terminal-tab-new"
        type="button"
        aria-label={t("tabs.new_tab")}
        title={t("tabs.new_tab")}
        disabled={!canCreate}
        onClick={onCreate}
      >
        <Icon name="plus" />
      </button>
      {trailing_actions}
    </nav>
  );
}
