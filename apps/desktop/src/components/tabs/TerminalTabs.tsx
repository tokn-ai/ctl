import { useLocale } from "../../features/i18n/LocaleContext";
import { useEffect, useRef, useState, type CSSProperties, type KeyboardEvent, type ReactNode } from "react";
import type { AttachmentViewState, SessionSummary, ShellStateSummary, TaskRun, ViewLayout } from "../../lib/types";
import { terminalTabStatus } from "../../features/tabs/terminalTabStatus";
import { formatTerminalTitle } from "../../features/tabs/terminalTitle";
import { sessionKey, targetKey, targetLabel } from "../../features/targets/targets";
import { hostColor, hostIdColor } from "../../features/workspace/hostColor";
import { SessionIcon, sessionIconLabel } from "../sessions/SessionIcon";
import { Icon } from "../ui/Icon";
import "../ui/controlPopover.css";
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
  on_rename?(session: SessionSummary): void;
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
  directory?: string | null;
  title_context?: string;
  close_label: string;
  close_hint: string;
  icon: ReactNode;
  children: ReactNode;
  on_select(): void;
  on_close(): void;
  on_actions?(trigger: HTMLButtonElement): void;
  actions_open?: boolean;
}

function WorkspaceTab({
  active, title, host, host_label, host_color, status_label, attachment_status, description, directory, title_context,
  close_label, close_hint, icon, children,
  on_select, on_close, on_actions, actions_open,
}: WorkspaceTabProps) {
  const { t } = useLocale();
  const hint = t("tabs.title", { title, host });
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
        aria-label={t("tabs.select_label", { title, host })}
        aria-description={[description, status_label, title_context].filter(Boolean).join(" · ")}
        aria-haspopup={on_actions ? "menu" : undefined}
        aria-expanded={on_actions ? actions_open : undefined}
        aria-keyshortcuts={on_actions ? "Shift+F10" : undefined}
        data-attachment-status={attachment_status}
        title={title_context ? `${hint}\n${title_context}` : hint}
        onClick={on_select}
        onContextMenu={on_actions ? (event) => {
          event.preventDefault();
          on_actions(event.currentTarget);
        } : undefined}
        onKeyDown={on_actions ? (event) => {
          if (event.key === "ContextMenu" || (event.key === "F10" && event.shiftKey)) {
            event.preventDefault();
            on_actions(event.currentTarget);
          }
        } : undefined}
      >
        {icon}
        <span className="terminal-tab-copy">
          <span className="terminal-tab-title">{children}</span>
          <span className="terminal-tab-detail">
            <span className="terminal-tab-host">{host_label ?? host}</span>
            <span aria-hidden="true">·</span>
            <span className="terminal-tab-status">{status_label}</span>
            {directory ? <>
              <span aria-hidden="true">·</span>
              <span className="terminal-tab-path"><bdi dir="ltr">{directory}</bdi></span>
            </> : null}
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

interface TabActions {
  session_key: string;
  trigger: HTMLButtonElement;
  left: number;
  top: number;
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
  on_rename,
  onCreate,
}: TerminalTabsProps) {
  const { t, locale } = useLocale();
  const [actions, setActions] = useState<TabActions | null>(null);
  const menu = useRef<HTMLDivElement>(null);
  const action_session = actions && tabs.find((tab) => sessionKey(tab) === actions.session_key);

  useEffect(() => {
    if (!actions) return;
    const close = () => setActions(null);
    const closeOutside = (event: Event) => {
      if (event.target instanceof Node && !menu.current?.contains(event.target)) close();
    };
    document.addEventListener("pointerdown", closeOutside);
    document.addEventListener("focusin", closeOutside);
    window.addEventListener("resize", close);
    return () => {
      document.removeEventListener("pointerdown", closeOutside);
      document.removeEventListener("focusin", closeOutside);
      window.removeEventListener("resize", close);
    };
  }, [actions]);

  function openActions(session_key: string, trigger: HTMLButtonElement) {
    const { left, bottom } = trigger.getBoundingClientRect();
    setActions({ session_key, trigger, left, top: bottom + 4 });
  }

  const terminalNodes = tabs.map((tab) => {
    const key = sessionKey(tab);
    const host_id = tab.target.kind === "local" ? "local" : tab.target.host_id ?? targetKey(tab.target);
    const shell_state = shellStates.get(key);
    const layout = session_layouts?.get(key);
    const title = formatTerminalTitle(tab, shell_state ?? null);
    const name = tab.name || title.path;
    const directory = title.path === name ? null : title.path;
    const command = title.command === name || title.command === directory ? null : title.command;
    const title_context = [directory, command].filter(Boolean).join(" — ");
    const status = terminalTabStatus(tab, attachment_states.get(key));
    return {
      tab_key: key,
      node: (
        <WorkspaceTab
          key={key}
          active={key === activeSessionKey}
          title={name}
          host={targetLabel(tab.target, locale)}
          host_label={tab.target.kind === "local" ? t("shell.local") : undefined}
          host_color={hostColor(tab.target, host_colors[host_id])}
          status_label={t(status.label_id)}
          attachment_status={status.kind}
          description={sessionIconLabel(shell_state?.shell_type, layout, locale)}
          directory={directory}
          title_context={title_context}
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
          on_actions={on_rename ? (trigger) => openActions(key, trigger) : undefined}
          actions_open={actions?.session_key === key}
        >
          <span className="terminal-tab-name"><bdi>{name}</bdi></span>
          {command ? (
            <>
              <span className="terminal-tab-separator" aria-hidden="true">—</span>
              <span className="terminal-tab-command">{command}</span>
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
      <div
        className="terminal-tab-list"
        role="tablist"
        onKeyDown={navigateTabs}
        onScroll={actions ? () => setActions(null) : undefined}
      >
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
      {actions && action_session && on_rename ? (
        <div
          ref={menu}
          className="control-popover-content terminal-tab-actions"
          role="menu"
          aria-label={t("tabs.session_actions", { name: action_session.name })}
          style={{ left: `clamp(8px, ${actions.left}px, calc(100vw - 208px))`, top: actions.top }}
          onKeyDown={(event) => {
            if (event.key === "Escape") {
              event.preventDefault();
              event.stopPropagation();
              setActions(null);
              actions.trigger.focus({ preventScroll: true });
            }
          }}
        >
          <button
            type="button"
            role="menuitem"
            tabIndex={-1}
            autoFocus
            onClick={() => {
              setActions(null);
              actions.trigger.focus({ preventScroll: true });
              on_rename(action_session);
            }}
          >
            {t("command.rename_session")}
          </button>
        </div>
      ) : null}
    </nav>
  );
}
