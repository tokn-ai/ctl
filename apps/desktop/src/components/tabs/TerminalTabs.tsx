import { useLocale } from "../../features/i18n/LocaleContext";
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type CSSProperties, type KeyboardEvent, type MouseEvent, type PointerEvent, type ReactNode } from "react";
import type { AttachmentViewState, SessionSummary, ShellStateSummary, TaskRun, ViewLayout } from "../../lib/types";
import { terminalTabStatus } from "../../features/tabs/terminalTabStatus";
import { tabDirectoryLabels } from "../../features/tabs/tabDirectories";
import { labelOffsets } from "../../features/tabs/sharedPrefixes";
import { commandBesideName, formatTerminalTitle } from "../../features/tabs/terminalTitle";
import {
  adjacentTabKey, renderedTabOrder, reorderTab, tabCloseTargets, tabMovePlacement, type TabCloseScope, type TabPlacement,
} from "../../features/tabs/tabState";
import { sessionKey, targetKey, targetLabel } from "../../features/targets/targets";
import { hostColor, hostIdColor } from "../../features/workspace/hostColor";
import { SessionIcon, sessionIconLabel } from "../sessions/SessionIcon";
import { TaskStateIcon } from "../tasks/TaskStateIcon";
import { matchesMenuShortcut, useMenuShortcut } from "../ui/menuShortcut";
import { COMMAND_IDS } from "../../features/commands/commandIds";
import { Icon } from "../ui/Icon";
import { DirectoryLabel } from "../ui/DirectoryLabel";
import { TabViewport, focusTabTitle, revealTab } from "./TabViewport";
import { SearchLabel } from "../ui/SearchLabel";
import { closeOnMiddleClick } from "./closeOnMiddleClick";
import { useTabShortcuts, type TabShortcut } from "./useTabShortcuts";
import { ActionMenu, type MenuAction } from "../ui/ActionMenu";
import { tabThroughControls } from "../ui/controlFocus";
import { guardButtonPress, suppressKeyRepeats } from "../ui/keyRelease";
import { TabLaunchMenu, type TabLaunchMenuProps } from "./TabLaunchMenu";
import "./TerminalTabs.css";

export interface ExtraTab {
  tab_key: string;
  title: string;
  host: string;
  host_id?: string;
  status: TaskRun["state"];
}

interface TerminalTabsProps extends TabLaunchMenuProps {
  leading_actions?: ReactNode;
  trailing_actions?: ReactNode;
  extra_tabs?: ExtraTab[];
  tab_order?: string[];
  on_select_extra?(key: string): void;
  on_close_extra?(key: string): void;
  on_close_group?(anchor_key: string, scope: TabCloseScope, tab_keys: readonly string[]): void;
  closing_tab_keys?: ReadonlySet<string>;
  tabs: readonly SessionSummary[];
  attachment_states: ReadonlyMap<string, AttachmentViewState>;
  shellStates: ReadonlyMap<string, ShellStateSummary>;
  session_layouts?: ReadonlyMap<string, ViewLayout>;
  zoomed_session_keys?: ReadonlySet<string>;
  host_colors?: Readonly<Record<string, string>>;
  unseen_output_keys?: ReadonlySet<string>;
  pinned_tab_keys?: readonly string[];
  activeSessionKey: string | null;
  on_resume?(): void;
  on_browse(tab_key: string): void;
  onSelect(session: SessionSummary): void;
  onClose(session: SessionSummary): void;
  on_rename?(session: SessionSummary): void;
  folder_actions?(session: SessionSummary): MenuAction[];
  can_rename?(key: string): boolean;
  on_toggle_pin?(tab_key: string): void;
  on_reorder?(tab_key: string, anchor_key: string, placement: TabPlacement["side"]): void;
}

interface WorkspaceTabProps {
  closing: boolean;
  tab_key: string;
  tab_stop: boolean;
  shortcut?: TabShortcut;
  active: boolean;
  title: string;
  host: string;
  host_label: string;
  host_offset?: number;
  host_color: string;
  status_label: string;
  pinned: boolean;
  unseen_output?: boolean;
  attachment_status?: ReturnType<typeof terminalTabStatus>["kind"];
  description?: string;
  directory?: ReactNode;
  title_context?: string;
  close_label: string;
  close_hint: string;
  icon: ReactNode;
  children: ReactNode;
  on_select(): void;
  on_close?(): void;
  on_actions?(trigger: HTMLButtonElement): void;
  actions_open?: boolean;
  reorderable: boolean;
  dragging?: boolean;
  drop_placement?: TabPlacement["side"];
}

function WorkspaceTab({
  tab_key, tab_stop, shortcut, active, title, host, host_label, host_offset, host_color, status_label: tab_status, pinned, unseen_output, attachment_status, description, directory, title_context,
  close_label, close_hint, icon, children, closing,
  on_select, on_close, on_actions, actions_open, reorderable, dragging, drop_placement,
}: WorkspaceTabProps) {
  const { t } = useLocale();
  const hint = t("tabs.title", { title, host });
  const tooltip = shortcut ? t("tabs.switcher_shortcut", { title: hint, shortcut: shortcut.label }) : hint;
  const shortcuts = [shortcut?.aria, on_actions && "Shift+F10", reorderable && "Shift+ArrowLeft Shift+ArrowRight"];
  const pin_status = pinned ? t("tabs.pinned") : null;
  const output_status = unseen_output ? t("tabs.unseen_output") : null;
  const status_label = closing ? t("tabs.closing") : tab_status;
  const show_status = closing || attachment_status !== "live" || !directory;
  const show_folder = !closing && directory && (attachment_status === "live" || attachment_status === "saved");
  const short_status = !closing && (attachment_status === "connecting" || attachment_status === "reconnecting" ||
    attachment_status === "disconnected" || attachment_status === "missing" || attachment_status === "error")
    ? t(`tabs.short_${attachment_status}`) : undefined;
  return (
    <div
      className={`terminal-tab ${active ? "active" : ""}`}
      data-tab-key={tab_key}
      data-rename-key={closing || !attachment_status ? "" : tab_key}
      data-dragging={dragging || undefined}
      data-drop-placement={drop_placement}
      data-unseen-output={unseen_output || undefined}
      data-pinned={pinned || undefined}
      style={{ "--host-color": host_color } as CSSProperties}
      {...closeOnMiddleClick(on_close && !dragging ? (target) => closeFromTab(target, on_close) : undefined)}
    >
      <button
        className="terminal-tab-select"
        type="button"
        role="tab"
        tabIndex={tab_stop ? 0 : -1}
        aria-selected={active}
        aria-disabled={closing || undefined}
        aria-busy={closing || undefined}
        aria-label={t("tabs.select_label", { title, host })}
        aria-description={[description, status_label, pin_status, output_status, title_context].filter(Boolean).join(" · ")}
        aria-haspopup={on_actions ? "menu" : undefined}
        aria-expanded={on_actions ? actions_open : undefined}
        aria-keyshortcuts={shortcuts.filter(Boolean).join(" ") || undefined}
        data-attachment-status={closing ? undefined : attachment_status}
        title={[tooltip, status_label, title_context, pin_status, output_status].filter(Boolean).join("\n")}
        onClick={closing ? undefined : on_select}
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
        <span className="terminal-tab-symbol">
          {icon}
          {shortcut?.hint && <span className="terminal-tab-shortcut" aria-hidden="true">{shortcut.hint}</span>}
        </span>
        <span className="terminal-tab-copy">
          <span className="terminal-tab-title session-title">
            {pinned ? <Icon name="pin" size={13} class_name="terminal-tab-pin" /> : null}
            {children}
          </span>
          <span className="terminal-tab-detail">
            <span className="terminal-tab-host"><SearchLabel text={host_label} offset={host_offset} /></span>
            {show_status && <>
              <span aria-hidden="true">·</span>
              <span className="terminal-tab-status" aria-hidden="true">
                {short_status ? <>
                  <span className="tab-status-full">{status_label}</span>
                  <span className="tab-status-short">{short_status}</span>
                </> : status_label}
              </span>
            </>}
            {show_folder && <>
              <span className="terminal-tab-path-separator" aria-hidden="true">·</span>
              {directory}
            </>}
          </span>
        </span>
      </button>
      <button
        className="terminal-tab-close"
        data-rename-key=""
        type="button"
        tabIndex={-1}
        aria-label={close_label}
        title={close_hint}
        disabled={!on_close}
        onMouseDown={(event) => {
          if (event.button === 0 && !active) event.preventDefault();
        }}
        onClick={(event) => { if (on_close) closeFromTab(event.currentTarget, on_close); }}
      >
        <Icon name="close" size={14} />
      </button>
    </div>
  );
}

interface TabActions {
  tab_key: string;
  trigger: HTMLButtonElement;
  close_groups?: Record<TabCloseScope, ReadonlySet<string>>;
}

interface TabDrag {
  key: string;
  pointer: number;
  trigger: HTMLButtonElement;
  list: HTMLDivElement;
  start_x: number;
  start_y: number;
  x: number;
  y: number;
  started: boolean;
  frame: number | null;
}

function tabButton(target: EventTarget | null): HTMLButtonElement | null {
  return target instanceof Element ? target.closest<HTMLButtonElement>('button[role="tab"]') : null;
}

function buttonTabKey(trigger: HTMLButtonElement): string | undefined {
  return trigger.closest<HTMLElement>(".terminal-tab")?.dataset.tabKey;
}

/** The workspace handles active-tab changes once the close commits. Move
 * keyboard focus off a disappearing control, but leave a focused pane alone. */
function closeFromTab(trigger: HTMLElement, close: () => void) {
  const tab = trigger.closest(".terminal-tab");
  const list = tab?.closest('[role="tablist"]');
  const selected = list?.querySelector<HTMLButtonElement>('[role="tab"][aria-selected="true"]');
  if (selected && tab?.contains(document.activeElement) && !tab.contains(selected)) {
    focusTabTitle(selected);
  } else if (list?.childElementCount === 1) {
    list.closest(".terminal-tabs")?.querySelector<HTMLButtonElement>(".terminal-tab-launch")
      ?.focus({ preventScroll: true });
  }
  close();
}

function insideList(bounds: DOMRect, x: number, y: number): boolean {
  return x >= bounds.left && x <= bounds.right && y >= bounds.top && y <= bounds.bottom;
}

function dropPlacement(drag: TabDrag, pinned_tab_keys: readonly string[]): TabPlacement | null {
  const { list, key, x, y } = drag;
  const bounds = list.getBoundingClientRect();
  if (!insideList(bounds, x, y)) return null;
  const order: string[] = [];
  let placement: TabPlacement | null = null;
  let last_visible: string | undefined;
  for (const child of list.children) {
    if (!(child instanceof HTMLElement) || !child.dataset.tabKey) continue;
    const anchor_key = child.dataset.tabKey;
    order.push(anchor_key);
    const { left, right } = child.getBoundingClientRect();
    if (right <= bounds.left || left >= bounds.right) continue;
    last_visible = anchor_key;
    if (!placement && x <= right) {
      placement = { anchor_key, side: x < (left + right) / 2 ? "before" : "after" };
    }
  }
  if (!placement && last_visible) placement = { anchor_key: last_visible, side: "after" };
  return placement && reorderTab(order, key, placement, pinned_tab_keys) !== order ? placement : null;
}

function edgeScroll(drag: TabDrag): number {
  const { list, x, y } = drag;
  if (list.scrollWidth <= list.clientWidth) return 0;
  const bounds = list.getBoundingClientRect();
  if (!insideList(bounds, x, y)) return 0;
  const edge = Math.min(36, bounds.width / 3);
  if (edge <= 0) return 0;
  const penetration = Math.max(0, edge - Math.min(x - bounds.left, bounds.right - x));
  return Math.sign(x - (bounds.left + bounds.right) / 2) * Math.ceil(16 * penetration / edge);
}

function useTabDrag(on_drop: ((key: string, placement: TabPlacement) => void) | undefined, pinned_tab_keys: readonly string[]) {
  const drag = useRef<TabDrag | null>(null);
  const suppress_pointer_click = useRef(false);
  const [preview, setPreview] = useState<{ key: string; placement: TabPlacement | null } | null>(null);

  const releaseDrag = useCallback(() => {
    const current = drag.current;
    if (!current) return false;
    drag.current = null;
    if (current.frame !== null) cancelAnimationFrame(current.frame);
    if (current.trigger.hasPointerCapture?.(current.pointer)) current.trigger.releasePointerCapture(current.pointer);
    return true;
  }, []);

  const cancel = useCallback(() => {
    if (!releaseDrag()) return false;
    suppress_pointer_click.current = true;
    setPreview(null);
    return true;
  }, [releaseDrag]);

  useEffect(() => {
    const cancelOnEscape = (event: globalThis.KeyboardEvent) => {
      if (event.key === "Escape" && cancel()) {
        event.preventDefault();
        event.stopPropagation();
      }
    };
    window.addEventListener("blur", cancel);
    window.addEventListener("keydown", cancelOnEscape, true);
    return () => {
      window.removeEventListener("blur", cancel);
      window.removeEventListener("keydown", cancelOnEscape, true);
      releaseDrag();
    };
  }, [cancel, releaseDrag]);

  function updatePreview(current: TabDrag) {
    const placement = dropPlacement(current, pinned_tab_keys);
    setPreview((previous) => previous?.key === current.key &&
      previous.placement?.anchor_key === placement?.anchor_key && previous.placement?.side === placement?.side
      ? previous : { key: current.key, placement });
  }

  function scrollAtEdge(current: TabDrag) {
    if (current.frame !== null || !edgeScroll(current)) return;
    current.frame = requestAnimationFrame(() => {
      current.frame = null;
      if (drag.current !== current) return;
      const previous = current.list.scrollLeft;
      current.list.scrollLeft += edgeScroll(current);
      if (current.list.scrollLeft !== previous) {
        updatePreview(current);
        scrollAtEdge(current);
      }
    });
  }

  function updatePosition(current: TabDrag, event: PointerEvent<HTMLDivElement>) {
    current.x = event.clientX;
    current.y = event.clientY;
    current.started ||= Math.hypot(current.x - current.start_x, current.y - current.start_y) >= 6;
    if (current.started) {
      suppress_pointer_click.current = true;
      event.preventDefault();
    }
  }

  return {
    preview,
    handlers: {
      onPointerDown(event: PointerEvent<HTMLDivElement>) {
        if (event.button !== 0 || event.isPrimary === false) return;
        // Touch can keep its native swipe-to-scroll behavior on the strip.
        if (drag.current) cancel();
        suppress_pointer_click.current = false;
        if (!on_drop || event.pointerType === "touch") return;
        const trigger = tabButton(event.target);
        const key = trigger && buttonTabKey(trigger);
        if (!trigger || !key || event.ctrlKey || trigger.getAttribute("aria-disabled") === "true") return;
        const { pointerId: pointer, clientX: x, clientY: y } = event;
        drag.current = { key, trigger, pointer, list: event.currentTarget, start_x: x, start_y: y, x, y, started: false, frame: null };
        try { trigger.setPointerCapture?.(pointer); }
        catch { releaseDrag(); }
      },
      onPointerMove(event: PointerEvent<HTMLDivElement>) {
        const current = drag.current;
        if (!current || current.pointer !== event.pointerId) return;
        updatePosition(current, event);
        if (current.started) {
          updatePreview(current);
          scrollAtEdge(current);
        }
      },
      onPointerUp(event: PointerEvent<HTMLDivElement>) {
        const current = drag.current;
        if (!current || current.pointer !== event.pointerId) return;
        updatePosition(current, event);
        const placement = current.started ? dropPlacement(current, pinned_tab_keys) : null;
        const trigger_bounds = current.trigger.getBoundingClientRect();
        if (!current.started && trigger_bounds.width > 0 && !insideList(trigger_bounds, current.x, current.y)) {
          suppress_pointer_click.current = true;
        }
        releaseDrag();
        setPreview(null);
        if (placement) on_drop?.(current.key, placement);
      },
      onPointerCancel(event: PointerEvent<HTMLDivElement>) {
        if (drag.current?.pointer === event.pointerId) cancel();
      },
      onLostPointerCapture(event: PointerEvent<HTMLDivElement>) {
        if (drag.current?.pointer === event.pointerId) cancel();
      },
      onClickCapture(event: MouseEvent<HTMLDivElement>) {
        if (event.detail > 0 && suppress_pointer_click.current) {
          suppress_pointer_click.current = false;
          event.preventDefault();
          event.stopPropagation();
        }
      },
    },
  };
}

export function TerminalTabs({
  leading_actions,
  trailing_actions,
  extra_tabs = [],
  tab_order = [],
  on_select_extra,
  on_close_extra,
  on_close_group,
  closing_tab_keys,
  tabs,
  attachment_states,
  shellStates,
  session_layouts,
  zoomed_session_keys,
  host_colors = {},
  unseen_output_keys,
  pinned_tab_keys = [],
  activeSessionKey,
  launch_source,
  get_recently_closed,
  on_resume,
  on_browse,
  onSelect,
  onClose,
  on_rename,
  folder_actions,
  can_rename,
  on_toggle_pin,
  on_reorder,
}: TerminalTabsProps) {
  const { t, locale } = useLocale();
  const [actions, setActions] = useState<TabActions | null>(null);
  const [announcement, setAnnouncement] = useState("");
  const closeActions = useCallback(() => setActions(null), []);
  const pin_trigger = useRef<HTMLButtonElement | null>(null);
  const pending_move = useRef<{ key: string; position: number; focus?: HTMLButtonElement } | null>(null);
  const reorderable = Boolean(on_reorder && tabs.length + extra_tabs.length > 1);
  const drag = useTabDrag(reorderable ? applyMove : undefined, pinned_tab_keys);
  const pinned_keys = new Set(pinned_tab_keys);

  function openActions(tab_key: string, trigger: HTMLButtonElement) {
    // A new tab can arrive while the menu is open. Never add it to this request.
    const close_groups = on_close_group && {
      others: new Set(tabCloseTargets(available_keys, tab_key, pinned_tab_keys, "others")),
      right: new Set(tabCloseTargets(available_keys, tab_key, pinned_tab_keys, "right")),
    };
    setActions({ tab_key, trigger, close_groups });
  }

  function dragProps(key: string) {
    return {
      closing: !!closing_tab_keys?.has(key),
      reorderable: reorderable && !closing_tab_keys?.has(key),
      dragging: drag.preview?.key === key,
      drop_placement: drag.preview?.placement?.anchor_key === key ? drag.preview.placement.side : undefined,
    };
  }

  const titles = useMemo(() => tabs.map((tab) => {
    const key = sessionKey(tab);
    const shell_state = shellStates.get(key);
    const title = formatTerminalTitle(tab, shell_state ?? null);
    const name = tab.name || title.path;
    const directory = title.path === name ? null : title.path;
    const command = commandBesideName(name, title.command === directory || title.command === shell_state?.cwd ? null : title.command);
    const title_context = [directory, command && title.command].filter(Boolean).join(" — ");
    return { tab, key, host_key: targetKey(tab.target), shell_state, name, directory, command, title_context };
  }), [tabs, shellStates]);
  const directories = useMemo(() => tabDirectoryLabels(titles), [titles]);
  const hosts = useMemo(() => tabs.map(({ target }) => (
    target.kind === "local" ? t("shell.local") : targetLabel(target, locale)
  )), [tabs, locale, t]);
  const name_offsets = useMemo(() => labelOffsets([
    ...titles.map(({ name }) => name), ...extra_tabs.map((tab) => tab.title),
  ]), [titles, extra_tabs]);
  const host_offsets = useMemo(() => labelOffsets([
    ...hosts, ...extra_tabs.map((tab) => tab.host),
  ]), [hosts, extra_tabs]);
  const ordered_keys = renderedTabOrder(tab_order, [...titles.map(({ key }) => key), ...extra_tabs.map((tab) => tab.tab_key)], pinned_tab_keys);
  const available_keys = closing_tab_keys?.size ? ordered_keys.filter((key) => !closing_tab_keys.has(key)) : ordered_keys;
  // Even while a restored selection is unavailable, keep one entry into the list.
  const tab_stop = activeSessionKey && available_keys.includes(activeSessionKey)
    ? activeSessionKey : available_keys[0] ?? ordered_keys[0];
  const shortcuts = useTabShortcuts(ordered_keys, closing_tab_keys);
  const rename_shortcut = useMenuShortcut("F2", COMMAND_IDS.renameSession);
  const terminalNodes = titles.map(({ tab, key, host_key, shell_state, name, command, title_context, directory }, index) => {
    const label = directories[index];
    const host_id = tab.target.kind === "local" ? "local" : tab.target.host_id ?? host_key;
    const layout = session_layouts?.get(key);
    const zoomed = zoomed_session_keys?.has(key);
    const status = terminalTabStatus(tab, attachment_states.get(key));
    const close = closing_tab_keys?.has(key) ? undefined : () => onClose(tab);
    return {
      tab_key: key,
      title: name,
      session: tab,
      close,
      node: (
        <WorkspaceTab
          key={key}
          tab_key={key}
          shortcut={shortcuts.get(key)}
          active={key === activeSessionKey}
          tab_stop={key === tab_stop}
          title={name}
          host={targetLabel(tab.target, locale)}
          host_label={hosts[index]}
          host_offset={host_offsets.get(hosts[index])}
          host_color={hostColor(tab.target, host_colors[host_id])}
          status_label={t(status.label_id)}
          pinned={pinned_keys.has(key)}
          unseen_output={unseen_output_keys?.has(key)}
          attachment_status={status.kind}
          description={sessionIconLabel(shell_state?.shell_type, layout, locale)}
          directory={directory && label && label.suffix !== name
            ? <DirectoryLabel class_name="terminal-tab-path" directory={directory}
                distinct_suffix={label.suffix} keep_start={label.keep_start} />
            : null}
          title_context={zoomed ? [t("pane.zoomed"), title_context].filter(Boolean).join(" · ") : title_context}
          close_label={t("tabs.close", { name: tab.name })}
          close_hint={t("tabs.close_session_hint")}
          icon={zoomed ? <Icon name="expand" size={16} class_name="terminal-tab-zoom" /> : (
            <SessionIcon
              shell_type={shell_state?.shell_type}
              layout={layout}
              class_name="tab-icon"
            />
          )}
          on_select={() => onSelect(tab)}
          on_close={close}
          on_actions={closing_tab_keys?.has(key) ? undefined : (trigger) => openActions(key, trigger)}
          actions_open={actions?.tab_key === key}
          {...dragProps(key)}
        >
          <span className="terminal-tab-name">
            <bdi><SearchLabel text={name} offset={name_offsets.get(name)} /></bdi>
          </span>
          {command ? (
            <>
              {!command.arguments_only && <span className="terminal-tab-separator" aria-hidden="true">—</span>}
              <span className="terminal-tab-command">{command.text}</span>
            </>
          ) : null}
        </WorkspaceTab>
      ),
    };
  });
  const extraNodes = extra_tabs.map((tab) => {
    const closing = closing_tab_keys?.has(tab.tab_key);
    const close = !closing && on_close_extra ? () => on_close_extra(tab.tab_key) : undefined;
    const has_actions = !closing && (close || on_toggle_pin || reorderable ||
      (on_close_group && available_keys.some((key) => key !== tab.tab_key && !pinned_keys.has(key))));
    const host_id = tab.host_id ?? (tab.host.toLowerCase() === "local" ? "local" : tab.host);
    return {
      tab_key: tab.tab_key,
      title: tab.title,
      session: null,
      close,
      node: (
        <WorkspaceTab
          key={tab.tab_key}
          tab_key={tab.tab_key}
          shortcut={shortcuts.get(tab.tab_key)}
          active={tab.tab_key === activeSessionKey}
          tab_stop={tab.tab_key === tab_stop}
          title={tab.title}
          host={tab.host}
          host_label={tab.host}
          host_offset={host_offsets.get(tab.host)}
          host_color={hostIdColor(host_id, host_colors[host_id])}
          status_label={t(`tasks.state_${tab.status}`)}
          pinned={pinned_keys.has(tab.tab_key)}
          unseen_output={unseen_output_keys?.has(tab.tab_key)}
          close_label={t("tabs.close", { name: tab.title })}
          close_hint={t("tabs.close_task_hint")}
          icon={<TaskStateIcon state={tab.status} />}
          on_select={() => on_select_extra?.(tab.tab_key)}
          on_close={close}
          on_actions={has_actions ? (trigger) => openActions(tab.tab_key, trigger) : undefined}
          actions_open={actions?.tab_key === tab.tab_key}
          {...dragProps(tab.tab_key)}
        >
          <span className="terminal-tab-name"><SearchLabel text={tab.title} offset={name_offsets.get(tab.title)} /></span>
        </WorkspaceTab>
      ),
    };
  });
  const by_key = new Map([...terminalNodes, ...extraNodes].map((tab) => [tab.tab_key, tab]));
  const action_tab = actions && by_key.get(actions.tab_key);

  function tabActions({ tab_key, trigger, close_groups }: TabActions, { session, close }: NonNullable<typeof action_tab>) {
    const items: MenuAction[] = [];
    if (session && on_rename) items.push({
      icon: "edit", title: t("session.rename_menu"), shortcut: rename_shortcut,
      disabled: can_rename && !can_rename(tab_key),
      run: () => on_rename(session),
    });
    if (session && folder_actions) items.push(...folder_actions(session));
    if (on_toggle_pin) items.push({
      icon: "pin", title: t(pinned_keys.has(tab_key) ? "tabs.unpin" : "tabs.pin"),
      run: () => {
        pin_trigger.current = trigger;
        on_toggle_pin(tab_key);
      },
    });
    if (reorderable) {
      for (const direction of [-1, 1] as const) {
        const placement = tabMovePlacement(ordered_keys, tab_key, direction, pinned_tab_keys);
        items.push({
          icon: direction === -1 ? "arrow_left" : "arrow_right",
          title: t(direction === -1 ? "tabs.move_left" : "tabs.move_right"),
          disabled: !placement,
          run: () => { if (placement) applyMove(tab_key, placement, trigger); },
        });
      }
    }
    // Keep End followed by Enter bound to the existing single-tab action.
    const close_start = items.length;
    if (on_close_group && close_groups) {
      let other_count = 0;
      for (const scope of ["others", "right"] as const) {
        const tab_keys = tabCloseTargets(available_keys, tab_key, pinned_tab_keys, scope)
          .filter((key) => close_groups[scope].has(key));
        const count = tab_keys.length;
        if (scope === "others") other_count = count;
        if (!count || (scope === "right" && count === other_count)) continue;
        const detail = scope === "others" && pinned_tab_keys.some((key) => key !== tab_key)
          ? t("tabs.keeps_pins") : undefined;
        const description = [t("tabs.close_group_count", { count }), detail].filter(Boolean).join(" · ");
        items.push({
          title: t(scope === "others" ? "tabs.close_others" : "tabs.close_right"),
          count, detail, description,
          run: () => on_close_group(tab_key, scope, tab_keys),
        });
      }
    }
    if (close) items.push({
      icon: "close", title: t("shell.close_tab"),
      detail: t(session ? "tabs.close_session_detail" : "tabs.close_task_detail"),
      run: () => closeFromTab(trigger, close),
    });
    if (close_start > 0 && items[close_start]) items[close_start].separator = true;
    return items;
  }

  const shouldFollow = useCallback(() => !pin_trigger.current && !pending_move.current, []);

  useLayoutEffect(() => {
    const trigger = pin_trigger.current;
    if (trigger) {
      pin_trigger.current = null;
      if (trigger.isConnected) focusTabTitle(trigger);
    }
    const pending = pending_move.current;
    if (!pending || ordered_keys[pending.position] !== pending.key) return;
    pending_move.current = null;
    const { focus } = pending;
    if (focus?.isConnected && (document.activeElement === focus || document.activeElement === document.body)) {
      focusTabTitle(focus);
    }
    setAnnouncement(t("tabs.moved_position", {
      name: by_key.get(pending.key)?.title ?? "",
      position: pending.position + 1,
      total: ordered_keys.length,
    }));
  });

  function applyMove(key: string, placement: TabPlacement, focus?: HTMLButtonElement) {
    if (!on_reorder) return;
    const next = reorderTab(ordered_keys, key, placement, pinned_tab_keys);
    if (next === ordered_keys) return;
    pending_move.current = { key, position: next.indexOf(key), focus };
    on_reorder(key, placement.anchor_key, placement.side);
  }

  function handleStripKeys(event: KeyboardEvent<HTMLElement>) {
    if (event.defaultPrevented || event.nativeEvent.isComposing || event.altKey || event.metaKey ||
        event.ctrlKey || !event.currentTarget.contains(event.target as Node)) return;
    if (event.key === "Tab") {
      tabThroughControls(event, "leave");
      if (event.defaultPrevented) revealTab(tabButton(document.activeElement)?.closest(".terminal-tab") ?? null);
    } else if (event.key === "Escape" && !event.repeat && !event.shiftKey && on_resume) {
      event.preventDefault();
      event.stopPropagation();
      suppressKeyRepeats(event);
      // A background tab can own keyboard focus without owning the pane.
      revealTab(event.currentTarget.querySelector(".terminal-tab.active"));
      on_resume();
    }
  }

  function handleTabKeys(event: KeyboardEvent<HTMLDivElement>) {
    if (event.altKey || event.ctrlKey || event.metaKey || event.defaultPrevented || event.nativeEvent.isComposing) return;
    const trigger = tabButton(event.target);
    const key = trigger && buttonTabKey(trigger);
    if (!key || !trigger) return;
    if (on_rename && !closing_tab_keys?.has(key) && matchesMenuShortcut(event, rename_shortcut)) {
      const session = by_key.get(key)?.session;
      if (!session || (can_rename && !can_rename(key))) return;
      event.preventDefault();
      event.stopPropagation();
      on_rename(session);
      return;
    }
    const direction = event.key === "ArrowLeft" ? -1 : event.key === "ArrowRight" ? 1 : null;
    if (event.shiftKey) {
      if (!reorderable || !direction || closing_tab_keys?.has(key)) return;
      event.preventDefault();
      const placement = tabMovePlacement(ordered_keys, key, direction, pinned_tab_keys);
      if (placement) applyMove(key, placement, trigger);
      return;
    }
    const destination = direction ? adjacentTabKey(ordered_keys, key, direction, closing_tab_keys?.size ? new Set(available_keys) : undefined)
      : event.key === "Home" ? available_keys[0] : event.key === "End" ? available_keys[available_keys.length - 1] : null;
    if (!destination) return;
    event.preventDefault();
    const next = event.currentTarget.children[ordered_keys.indexOf(destination)]?.querySelector<HTMLButtonElement>('[role="tab"]');
    if (!next) return;
    // Arrow navigation previews the tab. Only explicit activation may open SSH.
    focusTabTitle(next);
    on_browse(destination);
  }

  return (
    <nav className="terminal-tabs" aria-label={t("tabs.workspace_tabs")} onKeyDownCapture={guardButtonPress} onKeyDown={handleStripKeys}>
      {leading_actions}
      <TabViewport
        order={ordered_keys}
        active_key={activeSessionKey}
        unseen_output_keys={unseen_output_keys}
        should_follow={shouldFollow}
        data-dragging={Boolean(drag.preview) || undefined}
        onKeyDown={handleTabKeys}
        {...drag.handlers}
      >
        {ordered_keys.map((key) => by_key.get(key)?.node)}
      </TabViewport>
      <TabLaunchMenu launch_source={launch_source}
        get_recently_closed={get_recently_closed} />
      {trailing_actions}
      {reorderable ? <span className="terminal-tab-announcement" role="status" aria-atomic="true">{announcement}</span> : null}
      {actions && action_tab ? (
        <ActionMenu
          trigger={actions.trigger}
          anchor={actions.trigger.closest<HTMLElement>(".terminal-tab")}
          label={t("tabs.session_actions", { name: action_tab.title })}
          on_close={closeActions}
          actions={tabActions(actions, action_tab)}
        />
      ) : null}
    </nav>
  );
}
