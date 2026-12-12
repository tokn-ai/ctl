import { useCallback, useId, useState, type KeyboardEvent, type MouseEvent } from "react";
import { createPortal } from "react-dom";
import { ActionMenu, type MenuAction } from "../ui/ActionMenu";
import { Icon } from "../ui/Icon";
import { preventMiddleAutoscroll } from "../tabs/closeOnMiddleClick";

/** Keep the originating control for positioning and for returning keyboard focus. */
export function useSidebarMenu(disabled = false) {
  const [trigger, setTrigger] = useState<HTMLElement | null>(null);
  const dismiss = useCallback(() => setTrigger(null), []);
  const context_actions = {
    onContextMenu(event: MouseEvent<HTMLElement>) {
      event.preventDefault();
      if (!disabled) setTrigger(event.currentTarget);
    },
    onKeyDown(event: KeyboardEvent<HTMLElement>) {
      if (event.nativeEvent.isComposing || event.defaultPrevented) return;
      if (event.key === "ContextMenu" || (event.shiftKey && event.key === "F10")) {
        event.preventDefault();
        event.stopPropagation();
        if (!disabled) setTrigger(event.currentTarget);
      }
    },
  };
  function toggle(event: MouseEvent<HTMLButtonElement>) {
    setTrigger(trigger ? null : event.currentTarget);
  }
  return { trigger, dismiss, disabled, context_actions, toggle };
}

interface Props {
  menu: ReturnType<typeof useSidebarMenu>;
  label: string;
  actions(): MenuAction[];
}

export function SidebarMenu({ menu, label, actions }: Props) {
  const id = useId();
  const { trigger, disabled, context_actions, dismiss, toggle } = menu;
  return <>
    <button
      {...context_actions}
      className="session-action session-menu-trigger"
      type="button"
      aria-label={label}
      title={label}
      aria-haspopup="menu"
      aria-controls={trigger ? id : undefined}
      aria-expanded={!!trigger}
      onMouseDown={preventMiddleAutoscroll}
      onClick={toggle}
      disabled={disabled}
    >
      <Icon name="more" />
    </button>
    {/* The list clips its children and has sticky headings above the rows. */}
    {trigger && createPortal(
      <ActionMenu id={id} label={label} class_name="session-menu" trigger={trigger}
        anchor={trigger.closest<HTMLElement>(".host-group-header, .session-row")} align="end"
        actions={actions()} on_close={dismiss} />,
      document.body,
    )}
  </>;
}
