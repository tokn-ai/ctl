import { useLocale } from "../../features/i18n/LocaleContext";
import type { PaneStatus } from "../../features/terminal/useFocusedPane";
import type { ViewportMode } from "../../features/terminal/useViewportModes";
import type { GridFitControl } from "../../features/terminal/useGridFit";
import type { AttachmentViewState } from "../../lib/types";
import { useCallback, useEffect, useEffectEvent, useId, useLayoutEffect, useRef, useState, type ReactNode, type Ref } from "react";
import { createPortal } from "react-dom";
import { targetLabel } from "../../features/targets/targets";
import { ActionMenu, type MenuAction } from "../ui/ActionMenu";
import { useActionMenu } from "../ui/useActionMenu";
import { ControlPopover, type ControlPopoverHandle } from "../ui/ControlPopover";
import { availableControl, tabThroughControls } from "../ui/controlFocus";
import { DirectoryLabel } from "../ui/DirectoryLabel";
import { Icon } from "../ui/Icon";
import { TerminalStatistics } from "./TerminalStatistics";
import { suppressKeyRepeats } from "../ui/keyRelease";
import { SessionDetails } from "./SessionDetails";
import { createStatusGroups, type StatusField } from "./statusItems";
import { useStatusCopy, type CopyResult } from "./useStatusCopy";
import "./StatusBar.css";

interface StatusFolderProps {
  folder: StatusField;
  ref: Ref<HTMLButtonElement>;
  actions?: readonly MenuAction[];
}

function StatusFolder({ folder, ref, actions }: StatusFolderProps) {
  const { t } = useLocale();
  const { copy, resultFor } = useStatusCopy();
  const id = useId();
  const menu = useActionMenu(!actions?.length);
  const label = <DirectoryLabel class_name="status-session-folder" directory={folder.value} />;
  if (!folder.raw) {
    return <span className="status-session-location"><Icon name="folder" size={15} />{label}</span>;
  }
  const result = resultFor(folder);
  const copied = result === "status.copied";
  const menu_label = t("status.folder_actions");
  const hint = !menu.disabled && t("tabs.switcher_shortcut", { title: menu_label, shortcut: "Shift+F10" });
  return <>
    <button ref={ref} type="button" className="status-session-location"
      {...(!menu.disabled && menu.context_actions)}
      aria-label={folder.copy_label} aria-description={folder.raw}
      aria-keyshortcuts={menu.disabled ? undefined : "Shift+F10"}
      aria-controls={menu.trigger ? id : undefined}
      aria-expanded={menu.trigger ? true : undefined}
      title={[folder.copy_label, folder.raw, hint].filter(Boolean).join("\n")}
      onMouseDown={(event) => {
        // A pointer copy should leave typing in the focused terminal.
        if (event.button === 0) event.preventDefault();
      }}
      onClick={() => { menu.dismiss(); void copy(folder); }}>
      {copied ? <Icon name="check" class_name="status-folder-copied" size={15} /> : <>
        <Icon name="folder" class_name="status-folder-icon" size={15} />
        <Icon name="copy" class_name="status-folder-copy" size={15} />
      </>}
      {label}
      <span className="status-folder-feedback" aria-live="polite" data-copied={copied || undefined}>
        {result && t(result)}
      </span>
    </button>
    {menu.trigger && actions && createPortal(
      <ActionMenu id={id} label={menu_label} trigger={menu.trigger} actions={actions} on_close={menu.dismiss} />,
      document.body,
    )}
  </>;
}

function FitButton({ fit }: { fit: GridFitControl }) {
  const { t } = useLocale();
  // Keep the keyboard target until blur if a resize makes the grid fit.
  const [focused, setFocused] = useState(false);
  if (!fit.enabled && !fit.can_shrink && !focused) return null;
  const label = t("layout.fit_text");
  const size = fit.enabled ? t("layout.text_size_px", { size: fit.size }) : undefined;
  const description = [size, fit.clipped && t("layout.minimum_text_size")].filter(Boolean).join(" ");
  const action = fit.enabled ? t("layout.stop_fitting") : label;
  return (
    <button type="button" className="status-fit" aria-label={label} aria-pressed={fit.enabled}
      aria-description={description || undefined} title={description ? `${action}\n${description}` : action}
      onMouseDown={(event) => { if (event.button === 0) event.preventDefault(); }}
      onFocus={() => setFocused(true)} onBlur={() => setFocused(false)} onClick={fit.toggle}>
      {t("layout.fit_short")}{size && <span>{size}</span>}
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
  session_state?: AttachmentViewState;
  secondary?: PaneStatus;
  focused_terminal_id?: string;
  details_ref?: Ref<ControlPopoverHandle>;
  on_resume?(): void;
  details_shortcut?: string;
  folder_actions?: readonly MenuAction[];
  folder_copy_result?: CopyResult;
  grid_fit?: GridFitControl;
  viewport_mode?: ViewportMode;
  children?: ReactNode;
  show_terminal?: boolean;
  context_label?: string;
  focus_session_name?: string;
  inert?: boolean;
}

export function StatusBar({
  state, session_state, secondary, focused_terminal_id, details_ref, details_shortcut, on_resume, children,
  folder_actions, folder_copy_result,
  show_terminal = true, context_label, focus_session_name, grid_fit, viewport_mode, inert,
}: StatusBarProps) {
  const { t, locale } = useLocale();
  const groups = show_terminal ? createStatusGroups(state, locale, secondary, session_state, viewport_mode) : null;
  const host = state.session ? targetLabel(state.session.target, locale) : t("status.no_session");
  const details_label = t("status.session_details");
  const details_title = details_shortcut
    ? t("tabs.switcher_shortcut", { title: details_label, shortcut: details_shortcut })
    : details_label;

  const footer = useRef<HTMLElement>(null);
  // Record focus before the button is removed. A disconnect or pane change
  // can leave the document body focused, outside the footer's Escape handler.
  const lost_folder_focus = useRef(false);
  const trackFolder = useCallback((button: HTMLButtonElement | null) => {
    if (!button) return;
    return () => {
      const menu_id = button.getAttribute("aria-controls");
      lost_folder_focus.current = document.activeElement === button ||
        !!(menu_id && document.getElementById(menu_id)?.contains(document.activeElement));
    };
  }, []);
  useLayoutEffect(() => {
    if (!lost_folder_focus.current) return;
    lost_folder_focus.current = false;
    if (inert || document.activeElement !== document.body) return;
    const details = footer.current?.querySelector<HTMLButtonElement>(".status-session > .control-popover > button");
    if (details && availableControl(details)) details.focus({ preventScroll: true });
  });

  const handleKeyDown = useEffectEvent((event: KeyboardEvent) => {
    if (event.key !== "Tab" && event.key !== "Escape") return;
    const root = footer.current;
    if (inert || event.defaultPrevented || event.isComposing || event.altKey || event.ctrlKey || event.metaKey ||
        !(event.target instanceof Element) || !root?.contains(event.target) ||
        event.target.closest('[role="menu"], [role="dialog"]')) return;
    if (event.key === "Tab") {
      tabThroughControls(event, "leave", root);
    } else if (on_resume && !event.shiftKey && !event.repeat && !root.querySelector('[aria-expanded="true"]')) {
      event.preventDefault();
      suppressKeyRepeats(event);
      on_resume();
    }
  });
  useEffect(() => {
    // Pane buttons are portaled into the footer from the terminal. Listen
    // after React has given open menus and popovers their own keyboard events.
    window.addEventListener("keydown", handleKeyDown);
    return () => window.removeEventListener("keydown", handleKeyDown);
  }, []);

  return (
    <footer ref={footer} className="status-bar" aria-label={t("status.workspace_status")} inert={inert}>
      <div className="status-context">
        <div className="status-session">
          {groups ? <ControlPopover ref={details_ref} label={details_label} title={`${details_title}\n${host}`}
            on_pointer_resume={on_resume}
            trigger_content={<>
              <span className={`connection-dot ${groups.phase}`} aria-hidden="true" />
              <bdi>{host}</bdi>
              <Icon name="chevron_up" size={10} />
            </>}>
            <SessionDetails host={host} name={state.session?.name} groups={groups} />
          </ControlPopover> : <span className="status-item">{context_label ?? t("status.tasks")}</span>}
          {focus_session_name && <bdi className="status-session-name" title={focus_session_name}>{focus_session_name}</bdi>}
          {/* A changed path must dismiss its menu before a different action can run. */}
          {groups?.current_directory && (
            <StatusFolder ref={trackFolder} folder={groups.current_directory} actions={folder_actions}
              key={JSON.stringify([state.attachment_id, focused_terminal_id, groups.current_directory.raw, !!folder_actions?.length])} />
          )}
        </div>
        {groups?.current_size && (
          <span className="status-pane-size" title={groups.current_size.title}>
            {groups.current_size.label}
          </span>
        )}
        {groups && grid_fit && <FitButton fit={grid_fit} />}
      </div>
      <span className="status-menu-feedback" aria-live="polite" data-copied={folder_copy_result === "status.copied" || undefined}>
        {folder_copy_result && t(folder_messages[folder_copy_result])}
      </span>
      <div className="status-alerts" role="status">
        {groups?.alerts.map((item) => <span key={item.key} data-alert={item.key} className={`status-item status-tone-${item.tone}`} title={item.title}>{item.label.toLocaleLowerCase(locale)}</span>)}
      </div>
      <TerminalStatistics session={show_terminal ? state.session : null} inert={inert} on_resume={on_resume} />
      {children}
    </footer>
  );
}
