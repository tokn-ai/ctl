import type { KeyboardEvent, RefObject } from "react";
import { useLocale } from "../../features/i18n/LocaleContext";
import { translate, type Locale } from "../../features/i18n/messages";
import { targetKey, targetLabel } from "../../features/targets/targets";
import { hostColor } from "../../features/workspace/hostColor";
import { hostPresentation } from "../../features/workspace/hostPresentation";
import type { ErrorDetails } from "../../lib/errors";
import type { ConnectionTarget, HostConnectionStatus, WorkspaceHost } from "../../lib/types";
import { Icon } from "../ui/Icon";
import { SearchLabel } from "../ui/SearchLabel";
import { HostColorPicker } from "./HostColorPicker";
import { HostDetailsCard } from "./HostDetailsCard";
import type { MenuAction } from "../ui/ActionMenu";
import { preserveTerminalFocus, terminalHasFocus } from "../ui/controlFocus";
import { useActionMenu } from "../ui/useActionMenu";
import { SidebarMenu } from "./SidebarMenu";
import { moveActions, moveWithKeys, move_shortcuts, type SidebarMoves } from "./useSidebarReorder";

interface Props {
  moves?: SidebarMoves;
  dragging?: boolean;
  target: ConnectionTarget;
  host_name: string;
  name_offset?: number;
  source_kind?: WorkspaceHost["source"];
  connection?: HostConnectionStatus;
  error?: ErrorDetails;
  connectable?: boolean;
  session_count: number;
  unseen_count: number;
  active_session?: string;
  active_row?: RefObject<HTMLDivElement | null>;
  children_id: string;
  expanded: boolean;
  query: string;
  color?: string;
  color_picker_disabled: boolean;
  creating: boolean;
  on_toggle(): void;
  on_color_change(color: string | undefined): void;
  on_new_shell(target: ConnectionTarget): void;
  on_add_existing(target: ConnectionTarget): void;
  on_connect(target: ConnectionTarget): void;
  on_disconnect?(target: ConnectionTarget): void;
  on_forward?(target: ConnectionTarget): void;
  on_settings?(target: ConnectionTarget): void;
}

function hostTitle(target: ConnectionTarget, locale: Locale): string {
  const lines = [targetLabel(target, locale)];
  if (target.kind === "ssh" && target.remote_info) {
    lines.push(
      translate(locale, "sidebar.agent", { version: target.remote_info.agent_version }),
      translate(locale, "sidebar.remote_id", { id: target.remote_info.remote_id }),
    );
    if (target.remote_info.bundle) {
      lines.push(
        translate(locale, "sidebar.bundle", { bundle: target.remote_info.bundle.bundle_id }),
        translate(locale, "sidebar.revision", { revision: target.remote_info.bundle.git_revision }),
      );
    }
  }
  return lines.join("\n");
}

export function HostHeader({
  moves, dragging,
  target, host_name, name_offset, source_kind, connection, error, connectable, session_count, unseen_count,
  active_session, active_row, children_id, expanded, query, color, color_picker_disabled,
  creating, on_toggle, on_color_change, on_new_shell, on_add_existing, on_connect, on_disconnect, on_forward, on_settings,
}: Props) {
  const { t, locale } = useLocale();
  const menu = useActionMenu();
  const key = targetKey(target);
  const label = targetLabel(target, locale);
  const new_shell = t("new_shell.on_host", { host: label });
  const unavailable = target.kind === "ssh" && !!target.unavailable;
  const can_expand = session_count > 0;
  const active_hint = active_session ? t("sidebar.active_session", { name: active_session }) : undefined;
  const output_hint = unseen_count ? t("tabs.unseen_count", { count: unseen_count }) : undefined;
  const presentation = hostPresentation(target, connection, error, locale);
  const host_status = presentation.connected && !presentation.operation_label
    ? presentation.connection_label
    : presentation.label;
  const source = source_kind === "ssh_config" ? { label: "SSH", hint: t("sidebar.ssh_config_source") }
    : source_kind === "tailscale" ? { label: "Tailscale", hint: t("sidebar.tailscale_source") } : null;
  const description = [active_hint, output_hint, source?.hint, presentation.description].filter(Boolean).join("\n");
  const details_description = [
    description,
    ...presentation.details.map((detail) => t("sidebar.detail", { label: detail.label, value: detail.value })),
  ].filter(Boolean).join("\n");

  function actions(): MenuAction[] {
    const busy = connection?.state === "connecting" || connection?.state === "disconnecting" ||
      connection?.operation?.state === "pending";
    const cannot_connect = target.kind === "ssh" && (busy || !(connectable ?? !unavailable));
    const items: MenuAction[] = [{
      icon: "terminal", title: t("sidebar.add_existing"),
      disabled: cannot_connect, run: () => on_add_existing(target),
    }];
    if (target.kind === "local") return [...items, ...moveActions(t, moves)];

    const disconnect = on_disconnect && (connection?.state === "connected" ||
      connection?.state === "disconnecting" ||
      (connection?.state === "error" && connection.method_names.length > 0));
    if (target.kind === "ssh" && !disconnect) items.unshift({
      icon: "plug", title: t("ssh_flow.connect"), label: t("sidebar.connect_to", { host: label }),
      tooltip: t("sidebar.connect_to", { host: hostTitle(target, locale) }),
      disabled: cannot_connect, run: () => on_connect(target),
    });
    if (on_forward) items.push({
      icon: "ports", title: t("shell.port_forwarding"), label: t("sidebar.forwards_for", { host: label }),
      run: () => on_forward(target),
    });
    if (target.kind === "local_wsl") return [...items, ...moveActions(t, moves)];
    if (on_settings) items.push({
      icon: "settings", title: t("host_settings.title"), label: t("sidebar.settings_for", { host: label }),
      run: () => on_settings(target),
    });
    items.push(...moveActions(t, moves));
    if (disconnect) items.push({
      icon: "unplug", title: t("sidebar.disconnect"), label: t("sidebar.disconnect_host", { host: label }),
      tooltip: t("sidebar.disconnect_host_hint"), detail: t("sidebar.disconnect_host_hint"),
      separator: true, disabled: busy, run: () => on_disconnect(target),
    });
    return items;
  }

  const current = active_session && active_session !== host_name &&
    <bdi className="host-group-current" aria-hidden="true">{active_session}</bdi>;
  const heading = <>
    {can_expand ? <Icon name={expanded ? "chevron_down" : "chevron_right"} size={12} />
      : <span className="host-chevron-spacer" aria-hidden="true" />}
    <span className="host-group-identity">
      <span
        className="host-group-name"
        role={target.kind === "ssh" ? "status" : undefined}
        aria-label={target.kind === "ssh" ? t("sidebar.host_status", { host: label, status: presentation.label }) : undefined}
        aria-description={details_description}
        data-tone={presentation.tone}
        data-connected={presentation.connected}
      ><SearchLabel text={host_name} offset={name_offset} query={query} /></span>
      {source && <span className="host-config-source" title={source.hint}>{source.label}</span>}
      {unseen_count > 0 && <span className="host-group-unseen" aria-hidden="true">
        <span>{t("sidebar.unseen_count", { count: unseen_count })}</span>
      </span>}
      {can_expand && <span className="host-group-count">{session_count}</span>}
      {target.kind !== "ssh" && current}
    </span>
    {target.kind === "ssh" ? <span
      className="host-group-state"
      data-tone={presentation.tone}
      data-connected={presentation.connected}
      aria-hidden="true"
    >
      <span>{host_status}</span>
      {current}
    </span> : null}
  </>;

  return (
    <div className="host-group-header" ref={active_row}>
      <HostDetailsCard
        host_name={host_name}
        label={presentation.label}
        tone={presentation.tone}
        details={presentation.details}
        description={description}
        suppressed={!!menu.trigger || dragging}
      >{(trigger_props) => {
        const props = {
          ...trigger_props,
          "data-search-key": `host:${key}`,
          "aria-description": details_description,
          "aria-keyshortcuts": moves ? move_shortcuts : "Shift+F10",
          onMouseDown: preserveTerminalFocus,
          onContextMenu: menu.context_actions.onContextMenu,
          onKeyDown(event: KeyboardEvent<HTMLElement>) {
            trigger_props.onKeyDown(event);
            menu.context_actions.onKeyDown(event);
            moveWithKeys(event, moves);
          },
        };
        return can_expand ? (
          <button {...props} className="host-group-toggle" type="button"
            aria-expanded={expanded} aria-current={active_session !== undefined ? "true" : undefined}
            aria-controls={children_id}
            aria-label={t("sidebar.toggle_host", { expanded: String(expanded), host: label })}
            onClick={(event) => {
              // Left and Right also toggle this heading via click().
              if (!event.detail || !terminalHasFocus()) event.currentTarget.focus({ preventScroll: true });
              menu.dismiss();
              on_toggle();
            }}
          >{heading}</button>
        ) : (
          <div {...props} className="host-group-label" tabIndex={0} aria-label={host_name}>{heading}</div>
        );
      }}</HostDetailsCard>
      <div className="host-color-control">
        {target.kind !== "ssh" ? <span className="host-color-fixed" title={t("sidebar.local_color")} aria-hidden="true">
          <span className="host-color-dot" style={{ background: hostColor(target) }} />
        </span> : <HostColorPicker
          host_name={label}
          color={hostColor(target, color)}
          connected={presentation.connected}
          default_color={hostColor(target)}
          disabled={color_picker_disabled}
          on_change={on_color_change}
        />}
      </div>
      <div className="host-group-actions">
        <button type="button" className="session-action host-new-shell"
          onClick={(event) => {
            // WebKit does not focus a button on pointer activation.
            event.currentTarget.focus({ preventScroll: true });
            on_new_shell(target);
          }}
          disabled={creating || unavailable}
          aria-label={new_shell} title={new_shell}
        >
          <Icon name="plus" size={16} />
        </button>
        <SidebarMenu menu={menu} label={t("sidebar.host_actions", { host: label })} actions={actions} />
      </div>
    </div>
  );
}
