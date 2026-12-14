import { Fragment, useCallback, useLayoutEffect, useRef, type ReactNode } from "react";
import { shortcutHint } from "../../features/commands/keybindings";
import { registerMenuTrigger } from "../../features/commands/commandFocus";
import { Icon, type IconName } from "./Icon";
import { DirectoryLabel } from "./DirectoryLabel";
import { matchesMenuShortcut, type MenuShortcut } from "./menuShortcut";
import { availableControl, focusActionByKey, isPageKey } from "./controlFocus";
import { guardButtonPress, suppressKeyRepeats } from "./keyRelease";
import "./controlPopover.css";
import "./ActionMenu.css";

export interface MenuAction {
  icon?: IconName;
  count?: number;
  title: string;
  label?: string;
  description?: string;
  detail?: string;
  directory?: string;
  tooltip?: string;
  shortcut?: MenuShortcut;
  /** Display-only hint for native shortcuts and multi-key sequences. */
  shortcut_label?: string;
  disabled?: boolean;
  checked?: boolean;
  controls?: string;
  separator?: boolean;
  danger?: boolean;
  run(): void;
}

type MenuPoint = { x: number; y: number };

type ActionMenuProps = {
  id?: string;
  label: string;
  class_name?: string;
  trigger: HTMLElement;
  /** Keep the entire owning row visible even if its button occupies just the title line. */
  anchor?: HTMLElement | null;
  /** Client coordinates of a pointer or caret. The trigger still owns focus. */
  point?: MenuPoint;
  align?: "start" | "end";
  initial_focus?: "first" | "last" | "menu";
  on_close(): void;
} & ({ children: ReactNode; actions?: never } | { actions: readonly MenuAction[]; children?: never });

function enabledItems(menu: HTMLElement) {
  return [...menu.querySelectorAll<HTMLButtonElement>('button:is([role="menuitem"], [role="menuitemcheckbox"])')]
    .filter(availableControl);
}

function availableTrigger(trigger: HTMLElement) {
  return trigger.isConnected && availableControl(trigger) && trigger.getAttribute("aria-disabled") !== "true";
}

function placeMenu(element: HTMLElement, rect: DOMRect, align: "start" | "end", point?: MenuPoint) {
  const width = element.offsetWidth;
  const height = element.offsetHeight;
  const below = rect.bottom + 4;
  const above = rect.top - height - 4;
  let left = align === "start" ? rect.left : rect.right - width;
  let top = below;
  if (point) {
    // Flip before clamping so a menu near an edge stays clear of the cursor.
    left = point.x + 4 + width <= window.innerWidth - 8 ? point.x + 4 : point.x - width - 4;
    top = point.y + 4 + height <= window.innerHeight - 8 ? point.y + 4 : point.y - height - 4;
  } else if (below + height > window.innerHeight - 8) {
    if (above >= 8) {
      top = above;
    } else {
      // A tall menu in a short window can otherwise cover its own row.
      const right_side = rect.right + 4;
      const left_side = rect.left - width - 4;
      if (right_side + width <= window.innerWidth - 8 || left_side >= 8) {
        left = right_side + width <= window.innerWidth - 8 ? right_side : left_side;
        top = rect.top + (rect.height - height) / 2;
      }
    }
  }
  element.style.left = `clamp(8px, ${left}px, calc(100vw - ${width + 8}px))`;
  element.style.top = `clamp(8px, ${top}px, calc(100dvh - ${height + 8}px))`;
}

/** Keep menus on screen, including actions for the last visible row. */
export function ActionMenu({ id, label, class_name, trigger, anchor, point, align = "start", initial_focus = "first", on_close, actions, children }: ActionMenuProps) {
  const menu = useRef<HTMLDivElement>(null);
  const closeOutside = useCallback((event: Event) => {
    if (!(event.target instanceof Node) || menu.current?.contains(event.target)) return;
    // Let the dropdown's own click handler toggle it closed.
    if (id && trigger.contains(event.target)) return;
    on_close();
  }, [id, trigger, on_close]);

  const closeAndRestoreFocus = useCallback(() => {
    // Returning focus fires focusin before React unmounts the menu.
    document.removeEventListener("focusin", closeOutside);
    on_close();
    trigger.focus({ preventScroll: true });
  }, [closeOutside, on_close, trigger]);

  function activate(action: MenuAction) {
    closeAndRestoreFocus();
    action.run();
  }

  useLayoutEffect(() => {
    const element = menu.current!;
    const owner = anchor ?? trigger;
    const rect = owner.getBoundingClientRect();
    const place = () => placeMenu(element, rect, align, point);
    place();
    // Focusing a split can supply its folder after the menu opens. Refit
    // against the original anchor without re-running the initial focus step.
    const observer = typeof ResizeObserver === "undefined" ? null : new ResizeObserver(place);
    observer?.observe(element);
    const items = enabledItems(element);
    const item = initial_focus === "menu" ? null : items[initial_focus === "last" ? items.length - 1 : 0];

    const dismissAndRestoreFocus = () => {
      // A layout change or global shortcut dismisses the menu without
      // clicking an item. Restore its origin without scrolling the page.
      if (element.contains(document.activeElement) && availableTrigger(trigger)) {
        closeAndRestoreFocus();
      } else on_close();
    };
    const closeOnScroll = (event: Event) => {
      if (!(event.target instanceof Node) || !event.target.contains(trigger)) return;
      // The scroll that revealed a row may arrive after its menu opens.
      // Dismiss only when the menu no longer lines up with that row.
      const current = owner.getBoundingClientRect();
      if (current.top !== rect.top || current.left !== rect.left ||
        current.bottom !== rect.bottom || current.right !== rect.right) dismissAndRestoreFocus();
    };
    const unregister = registerMenuTrigger(element, trigger, dismissAndRestoreFocus);
    // Opening from ArrowUp can target the last row of a scrollable group.
    (item ?? element).focus();
    document.addEventListener("pointerdown", closeOutside);
    document.addEventListener("focusin", closeOutside);
    document.addEventListener("scroll", closeOnScroll, true);
    window.addEventListener("resize", dismissAndRestoreFocus);
    return () => {
      observer?.disconnect();
      unregister();
      document.removeEventListener("pointerdown", closeOutside);
      document.removeEventListener("focusin", closeOutside);
      document.removeEventListener("scroll", closeOnScroll, true);
      window.removeEventListener("resize", dismissAndRestoreFocus);
    };
  }, [trigger, anchor, point?.x, point?.y, align, initial_focus, closeOutside, closeAndRestoreFocus, on_close]);

  useLayoutEffect(() => {
    if (!availableTrigger(trigger)) return on_close();
    const element = menu.current!;
    const focused = document.activeElement;
    // A live update can remove or disable the focused action. Keep shortcuts
    // scoped to this menu without making a different action the Enter target.
    if (focused === document.body || (focused instanceof HTMLElement && element.contains(focused) && !availableControl(focused))) {
      element.focus({ preventScroll: true });
    }
  });

  return (
    <div
      id={id}
      ref={menu}
      className={["control-popover-content", "action-menu", actions && "action-list", class_name].filter(Boolean).join(" ")}
      role="menu"
      tabIndex={-1}
      aria-label={label}
      onKeyDownCapture={guardButtonPress}
      onKeyDown={(event) => {
        if (event.key === "Escape" || event.key === "Tab") {
          // A portaled menu sits at the end of the document. Resume normal
          // forward Tab navigation from the button that opened it.
          if (event.key === "Escape") suppressKeyRepeats(event);
          if (event.key === "Escape" || event.shiftKey) event.preventDefault();
          event.stopPropagation();
          closeAndRestoreFocus();
        } else if (["ArrowDown", "ArrowUp", "Home", "End"].includes(event.key) || isPageKey(event)) {
          event.preventDefault();
          event.stopPropagation();
          focusActionByKey(event.currentTarget, enabledItems(event.currentTarget), event.key);
        } else {
          const action = actions?.find((item) => !item.disabled && matchesMenuShortcut(event, item.shortcut));
          if (!action) return;
          suppressKeyRepeats(event);
          event.preventDefault();
          event.stopPropagation();
          activate(action);
        }
      }}
    >
      {actions ? actions.map((action) => <Fragment key={action.title}>
        {(action.separator || action.danger) && <div role="separator" />}
        <button type="button" role={action.checked === undefined ? "menuitem" : "menuitemcheckbox"} tabIndex={-1}
          aria-checked={action.checked} aria-controls={action.controls}
          aria-label={action.label ?? action.title} aria-description={action.description ?? action.detail ?? action.directory ?? (action.disabled ? undefined : action.shortcut_label)}
          aria-keyshortcuts={action.disabled ? undefined : action.shortcut?.aria}
          title={action.tooltip} disabled={action.disabled} data-danger={action.danger || undefined}
          onClick={() => activate(action)}
        >
          {action.icon ? <Icon name={action.icon} size={15} /> : <span className="menu-icon-space" aria-hidden="true" />}
          <span className="menu-label">
            <span className="menu-title">
              {action.title}
              {!action.disabled && (action.shortcut_label || action.shortcut) &&
                <kbd>{action.shortcut_label ? shortcutHint(action.shortcut_label) : action.shortcut?.label}</kbd>}
            </span>
            {action.detail && <small>{action.detail}</small>}
            {action.directory && <small><DirectoryLabel directory={action.directory} /></small>}
          </span>
          {action.count !== undefined && <span className="menu-count" aria-hidden="true">{action.count}</span>}
          {action.checked && <Icon class_name="menu-check" name="check" size={15} />}
        </button>
      </Fragment>) : children}
    </div>
  );
}
