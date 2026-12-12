import { useLayoutEffect, useRef, type ReactNode } from "react";
import "../ui/controlPopover.css";
import "./TabMenu.css";

interface TabMenuProps {
  id?: string;
  label: string;
  trigger: HTMLButtonElement;
  align?: "start" | "end";
  initial_focus?: "first" | "last";
  on_close(): void;
  children: ReactNode;
}

function enabledItems(menu: HTMLElement) {
  return [...menu.querySelectorAll<HTMLButtonElement>('button[role="menuitem"]:enabled')];
}

/** Shared keyboard behavior for tab actions and the tab bar's dropdown. */
export function TabMenu({ id, label, trigger, align = "start", initial_focus = "first", on_close, children }: TabMenuProps) {
  const menu = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    const element = menu.current!;
    const rect = trigger.getBoundingClientRect();
    const left = align === "start" ? rect.left : rect.right - element.offsetWidth;
    element.style.left = `clamp(8px, ${left}px, calc(100vw - ${element.offsetWidth + 8}px))`;
    element.style.top = `${rect.bottom + 4}px`;
    const items = enabledItems(element);
    const item = items[initial_focus === "last" ? items.length - 1 : 0];
    (item ?? element).focus({ preventScroll: true });

    const closeOutside = (event: Event) => {
      if (!(event.target instanceof Node) || element.contains(event.target)) return;
      // Let the dropdown's own click handler toggle it closed.
      if (id && trigger.contains(event.target)) return;
      on_close();
    };
    document.addEventListener("pointerdown", closeOutside);
    document.addEventListener("focusin", closeOutside);
    window.addEventListener("resize", on_close);
    return () => {
      document.removeEventListener("pointerdown", closeOutside);
      document.removeEventListener("focusin", closeOutside);
      window.removeEventListener("resize", on_close);
    };
  }, [trigger, align, initial_focus, id, on_close]);

  return (
    <div
      id={id}
      ref={menu}
      className="control-popover-content terminal-tab-actions"
      role="menu"
      tabIndex={-1}
      aria-label={label}
      onKeyDown={(event) => {
        if (event.key === "Escape" || (id && event.shiftKey && event.key === "Tab")) {
          event.preventDefault();
          event.stopPropagation();
          on_close();
          trigger.focus({ preventScroll: true });
        } else if (["ArrowDown", "ArrowUp", "Home", "End"].includes(event.key)) {
          event.preventDefault();
          event.stopPropagation();
          const items = enabledItems(event.currentTarget);
          if (!items.length) return;
          const current = items.indexOf(document.activeElement as HTMLButtonElement);
          const next = event.key === "Home" ? 0 : event.key === "End" ? items.length - 1
            : (current + (event.key === "ArrowDown" ? 1 : -1) + items.length) % items.length;
          items[next].focus();
        }
      }}
    >
      {children}
    </div>
  );
}
