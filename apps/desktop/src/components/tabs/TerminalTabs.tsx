import { useLocale } from "../../features/i18n/LocaleContext";
import { useCallback, useEffect, useLayoutEffect, useRef, useState, type CSSProperties, type KeyboardEvent, type MouseEvent, type PointerEvent, type ReactNode } from "react";
import type { AttachmentViewState, SessionSummary, ShellStateSummary, TaskRun, ViewLayout } from "../../lib/types";
import { terminalTabStatus } from "../../features/tabs/terminalTabStatus";
import { tabDirectoryLabels } from "../../features/tabs/tabDirectories";
import { formatTerminalTitle } from "../../features/tabs/terminalTitle";
import { adjacentTabKey, renderedTabOrder, reorderTab, tabMovePlacement, type TabPlacement } from "../../features/tabs/tabState";
import { sessionKey, targetKey, targetLabel } from "../../features/targets/targets";
import { hostColor, hostIdColor } from "../../features/workspace/hostColor";
import { SessionIcon, sessionIconLabel } from "../sessions/SessionIcon";
import { Icon } from "../ui/Icon";
import { useTabShortcuts, type TabShortcut } from "./useTabShortcuts";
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
  unseen_output_keys?: ReadonlySet<string>;
  pinned_tab_keys?: readonly string[];
  activeSessionKey: string | null;
  canCreate: boolean;
  on_browse(tab_key: string): void;
  onSelect(session: SessionSummary): void;
  onClose(session: SessionSummary): void;
  on_rename?(session: SessionSummary): void;
  on_toggle_pin?(tab_key: string): void;
  on_reorder?(tab_key: string, anchor_key: string, placement: TabPlacement["side"]): void;
  onCreate(): void;
}

interface WorkspaceTabProps {
  tab_key: string;
  shortcut?: TabShortcut;
  active: boolean;
  title: string;
  host: string;
  host_label?: string;
  host_color: string;
  status_label: string;
  pinned: boolean;
  unseen_output?: boolean;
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
  reorderable: boolean;
  dragging?: boolean;
  drop_placement?: TabPlacement["side"];
}

function WorkspaceTab({
  tab_key, shortcut, active, title, host, host_label, host_color, status_label, pinned, unseen_output, attachment_status, description, directory, title_context,
  close_label, close_hint, icon, children,
  on_select, on_close, on_actions, actions_open, reorderable, dragging, drop_placement,
}: WorkspaceTabProps) {
  const { t } = useLocale();
  const hint = t("tabs.title", { title, host });
  const tooltip = shortcut ? t("tabs.switcher_shortcut", { title: hint, shortcut: shortcut.label }) : hint;
  const shortcuts = [shortcut?.aria, on_actions && "Shift+F10", reorderable && "Shift+ArrowLeft Shift+ArrowRight"];
  const pin_status = pinned ? t("tabs.pinned") : null;
  const output_status = unseen_output ? t("tabs.unseen_output") : null;
  return (
    <div
      className={`terminal-tab ${active ? "active" : ""}`}
      data-tab-key={tab_key}
      data-dragging={dragging || undefined}
      data-drop-placement={drop_placement}
      data-unseen-output={unseen_output || undefined}
      data-pinned={pinned || undefined}
      style={{ "--host-color": host_color } as CSSProperties}
    >
      <button
        className="terminal-tab-select"
        type="button"
        role="tab"
        aria-selected={active}
        aria-label={t("tabs.select_label", { title, host })}
        aria-description={[description, status_label, pin_status, output_status, title_context].filter(Boolean).join(" · ")}
        aria-haspopup={on_actions ? "menu" : undefined}
        aria-expanded={on_actions ? actions_open : undefined}
        aria-keyshortcuts={shortcuts.filter(Boolean).join(" ") || undefined}
        data-attachment-status={attachment_status}
        title={[tooltip, title_context, pin_status, output_status].filter(Boolean).join("\n")}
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
        <span className="terminal-tab-symbol">
          {icon}
          {shortcut?.hint && <span className="terminal-tab-shortcut" aria-hidden="true">{shortcut.hint}</span>}
        </span>
        <span className="terminal-tab-copy">
          <span className="terminal-tab-title">
            {pinned ? <Icon name="pin" size={13} class_name="terminal-tab-pin" /> : null}
            {children}
          </span>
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
  tab_key: string;
  trigger: HTMLButtonElement;
  left: number;
  top: number;
}

/** Reveal the full tab, including its close button, without moving focus or the page. */
function revealTab(tab: HTMLElement | null) {
  const list = tab?.parentElement;
  if (!tab || !list || list.dataset.dragging || !list.clientWidth || list.scrollWidth <= list.clientWidth) return;
  const bounds = list.getBoundingClientRect();
  const { left, right, width } = tab.getBoundingClientRect();
  if (left < bounds.left || width > bounds.width) {
    list.scrollLeft += Math.floor(left - bounds.left);
  } else if (right > bounds.right) {
    list.scrollLeft += Math.ceil(right - bounds.right);
  }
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
        if (!trigger || !key || event.ctrlKey) return;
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
  tabs,
  attachment_states,
  shellStates,
  session_layouts,
  host_colors = {},
  unseen_output_keys,
  pinned_tab_keys = [],
  activeSessionKey,
  canCreate,
  on_browse,
  onSelect,
  onClose,
  on_rename,
  on_toggle_pin,
  on_reorder,
  onCreate,
}: TerminalTabsProps) {
  const { t, locale } = useLocale();
  const [actions, setActions] = useState<TabActions | null>(null);
  const [announcement, setAnnouncement] = useState("");
  const tab_list = useRef<HTMLDivElement>(null);
  const menu = useRef<HTMLDivElement>(null);
  const pin_trigger = useRef<HTMLButtonElement | null>(null);
  const pending_move = useRef<{ key: string; position: number; focus?: HTMLButtonElement } | null>(null);
  const reorderable = Boolean(on_reorder && tabs.length + extra_tabs.length > 1);
  const drag = useTabDrag(reorderable ? applyMove : undefined, pinned_tab_keys);
  const pinned_keys = new Set(pinned_tab_keys);

  useEffect(() => {
    if (!actions) return;
    menu.current?.querySelector<HTMLButtonElement>('button[role="menuitem"]:not(:disabled)')?.focus();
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

  function openActions(tab_key: string, trigger: HTMLButtonElement) {
    const { left, bottom } = trigger.getBoundingClientRect();
    setActions({ tab_key, trigger, left, top: bottom + 4 });
  }

  function dragProps(key: string) {
    return {
      reorderable,
      dragging: drag.preview?.key === key,
      drop_placement: drag.preview?.placement?.anchor_key === key ? drag.preview.placement.side : undefined,
    };
  }

  const titles = tabs.map((tab) => {
    const key = sessionKey(tab);
    const shell_state = shellStates.get(key);
    const title = formatTerminalTitle(tab, shell_state ?? null);
    const name = tab.name || title.path;
    const directory = title.path === name ? null : title.path;
    const command = title.command === name || title.command === directory ? null : title.command;
    const title_context = [directory, command].filter(Boolean).join(" — ");
    return { tab, key, host_key: targetKey(tab.target), shell_state, name, directory, command, title_context };
  });
  const directories = tabDirectoryLabels(titles);
  const ordered_keys = renderedTabOrder(tab_order, [...titles.map(({ key }) => key), ...extra_tabs.map((tab) => tab.tab_key)], pinned_tab_keys);
  const shortcuts = useTabShortcuts(ordered_keys);
  const terminalNodes = titles.map(({ tab, key, host_key, shell_state, name, command, title_context }, index) => {
    const host_id = tab.target.kind === "local" ? "local" : tab.target.host_id ?? host_key;
    const layout = session_layouts?.get(key);
    const status = terminalTabStatus(tab, attachment_states.get(key));
    return {
      tab_key: key,
      title: name,
      session: tab,
      node: (
        <WorkspaceTab
          key={key}
          tab_key={key}
          shortcut={shortcuts.get(key)}
          active={key === activeSessionKey}
          title={name}
          host={targetLabel(tab.target, locale)}
          host_label={tab.target.kind === "local" ? t("shell.local") : undefined}
          host_color={hostColor(tab.target, host_colors[host_id])}
          status_label={t(status.label_id)}
          pinned={pinned_keys.has(key)}
          unseen_output={unseen_output_keys?.has(key)}
          attachment_status={status.kind}
          description={sessionIconLabel(shell_state?.shell_type, layout, locale)}
          directory={directories[index] === name ? null : directories[index]}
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
          on_actions={on_rename || on_toggle_pin || reorderable ? (trigger) => openActions(key, trigger) : undefined}
          actions_open={actions?.tab_key === key}
          {...dragProps(key)}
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
      title: tab.title,
      session: null,
      node: (
        <WorkspaceTab
          key={tab.tab_key}
          tab_key={tab.tab_key}
          shortcut={shortcuts.get(tab.tab_key)}
          active={tab.tab_key === activeSessionKey}
          title={tab.title}
          host={tab.host}
          host_color={hostIdColor(host_id, host_colors[host_id])}
          status_label={t(`tasks.state_${tab.status}`)}
          pinned={pinned_keys.has(tab.tab_key)}
          unseen_output={unseen_output_keys?.has(tab.tab_key)}
          close_label={t("tabs.close", { name: tab.title })}
          close_hint={t("tabs.close_task_hint")}
          icon={<span className={`task-state-dot ${tab.status}`} aria-hidden="true" />}
          on_select={() => on_select_extra?.(tab.tab_key)}
          on_close={() => on_close_extra?.(tab.tab_key)}
          on_actions={on_toggle_pin || reorderable ? (trigger) => openActions(tab.tab_key, trigger) : undefined}
          actions_open={actions?.tab_key === tab.tab_key}
          {...dragProps(tab.tab_key)}
        >
          <span className="terminal-tab-command">{tab.title}</span>
        </WorkspaceTab>
      ),
    };
  });
  const by_key = new Map([...terminalNodes, ...extraNodes].map((tab) => [tab.tab_key, tab]));
  const selected_index = activeSessionKey === null ? -1 : ordered_keys.indexOf(activeSessionKey);
  const action_tab = actions && by_key.get(actions.tab_key);
  const move_left = action_tab && tabMovePlacement(ordered_keys, action_tab.tab_key, -1, pinned_tab_keys);
  const move_right = action_tab && tabMovePlacement(ordered_keys, action_tab.tab_key, 1, pinned_tab_keys);

  // A fresh shell observation can rerender the whole strip while the user
  // is scrolling through background tabs. Follow selection and layout only.
  useLayoutEffect(() => {
    const list = tab_list.current;
    if (!list || selected_index < 0) return;
    const selected = list.querySelector<HTMLElement>(".terminal-tab.active");
    if (!selected) return;
    const follow = !pin_trigger.current && !pending_move.current;
    if (follow) revealTab(selected);
    if (typeof ResizeObserver === "undefined") return;
    let width = list.clientWidth;
    let followed_offset = follow ? list.scrollLeft : null;
    const observer = new ResizeObserver(() => {
      // A title can shrink and then grow during attach. The browser clamps
      // the offset when the strip shrinks, even without a user scroll.
      const max_offset = list.scrollWidth - list.clientWidth;
      if (list.clientWidth === width && (followed_offset === null ||
          list.scrollLeft !== Math.min(followed_offset, max_offset))) return;
      width = list.clientWidth;
      revealTab(selected);
      followed_offset = list.scrollLeft;
    });
    observer.observe(list);
    for (const tab of list.children) {
      observer.observe(tab);
      if (tab === selected) break;
    }
    return () => observer.disconnect();
  }, [activeSessionKey, selected_index]);

  useLayoutEffect(() => {
    const trigger = pin_trigger.current;
    if (trigger) {
      pin_trigger.current = null;
      if (trigger.isConnected) {
        trigger.focus({ preventScroll: true });
        revealTab(trigger.closest(".terminal-tab"));
      }
    }
    const pending = pending_move.current;
    if (!pending || ordered_keys[pending.position] !== pending.key) return;
    pending_move.current = null;
    const { focus } = pending;
    if (focus?.isConnected && (document.activeElement === focus || document.activeElement === document.body)) {
      focus.focus({ preventScroll: true });
      revealTab(focus.closest(".terminal-tab"));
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

  function handleTabKeys(event: KeyboardEvent<HTMLDivElement>) {
    if (event.altKey || event.ctrlKey || event.metaKey || event.defaultPrevented) return;
    const trigger = tabButton(event.target);
    const key = trigger && buttonTabKey(trigger);
    if (!key || !trigger) return;
    const direction = event.key === "ArrowLeft" ? -1 : event.key === "ArrowRight" ? 1 : null;
    if (event.shiftKey) {
      if (!reorderable || !direction) return;
      event.preventDefault();
      const placement = tabMovePlacement(ordered_keys, key, direction, pinned_tab_keys);
      if (placement) applyMove(key, placement, trigger);
      return;
    }
    const destination = direction ? adjacentTabKey(ordered_keys, key, direction)
      : event.key === "Home" ? ordered_keys[0] : event.key === "End" ? ordered_keys[ordered_keys.length - 1] : null;
    if (!destination) return;
    event.preventDefault();
    const next = event.currentTarget.children[ordered_keys.indexOf(destination)]?.querySelector<HTMLButtonElement>('[role="tab"]');
    if (!next) return;
    // Arrow navigation previews the tab. Only explicit activation may open SSH.
    next.focus({ preventScroll: true });
    revealTab(next.closest(".terminal-tab"));
    on_browse(destination);
  }

  return (
    <nav className="terminal-tabs" aria-label={t("tabs.workspace_tabs")}>
      {leading_actions}
      <div
        ref={tab_list}
        className="terminal-tab-list"
        role="tablist"
        data-reorderable={reorderable || undefined}
        data-dragging={Boolean(drag.preview) || undefined}
        onKeyDown={handleTabKeys}
        onScroll={actions ? () => setActions(null) : undefined}
        {...drag.handlers}
      >
        {ordered_keys.map((key) => by_key.get(key)?.node)}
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
      {reorderable ? <span className="terminal-tab-announcement" role="status" aria-atomic="true">{announcement}</span> : null}
      {actions && action_tab && (on_toggle_pin || reorderable || action_tab.session && on_rename) ? (
        <div
          ref={menu}
          className="control-popover-content terminal-tab-actions"
          role="menu"
          aria-label={t("tabs.session_actions", { name: action_tab.title })}
          style={{ left: `clamp(8px, ${actions.left}px, calc(100vw - 208px))`, top: actions.top }}
          onKeyDown={(event) => {
            if (event.key === "Escape") {
              event.preventDefault();
              event.stopPropagation();
              setActions(null);
              actions.trigger.focus({ preventScroll: true });
            } else if (["ArrowDown", "ArrowUp", "Home", "End"].includes(event.key)) {
              event.preventDefault();
              const items = [...event.currentTarget.querySelectorAll<HTMLButtonElement>('button[role="menuitem"]:not(:disabled)')];
              const current = items.indexOf(document.activeElement as HTMLButtonElement);
              const next = event.key === "Home" ? 0 : event.key === "End" ? items.length - 1
                : (current + (event.key === "ArrowDown" ? 1 : -1) + items.length) % items.length;
              items[next]?.focus();
            }
          }}
        >
          {on_rename && action_tab.session ? <button
            type="button"
            role="menuitem"
            tabIndex={-1}
            onClick={() => {
              setActions(null);
              actions.trigger.focus({ preventScroll: true });
              if (action_tab.session) on_rename(action_tab.session);
            }}
          >
            {t("command.rename_session")}
          </button> : null}
          {on_toggle_pin ? <button
            type="button"
            role="menuitem"
            tabIndex={-1}
            onClick={() => {
              pin_trigger.current = actions.trigger;
              setActions(null);
              on_toggle_pin(action_tab.tab_key);
            }}
          >
            {t(pinned_keys.has(action_tab.tab_key) ? "command.unpin_tab" : "command.pin_tab")}
          </button> : null}
          {reorderable ? ([
            [move_left, "command.move_tab_left"], [move_right, "command.move_tab_right"],
          ] as const).map(([placement, label]) => (
            <button
              key={label}
              type="button"
              role="menuitem"
              tabIndex={-1}
              disabled={!placement}
              onClick={() => {
                if (!placement) return;
                setActions(null);
                actions.trigger.focus({ preventScroll: true });
                applyMove(action_tab.tab_key, placement, actions.trigger);
              }}
            >
              {t(label)}
            </button>
          )) : null}
        </div>
      ) : null}
    </nav>
  );
}
